pub mod exclusions;
pub mod msi;
pub mod normal;
mod registry_traces;
pub mod rules;
pub mod tasks_shell;
pub mod traced;
pub mod uwp;

use crate::adjudicator::LeftoverAdjudicator;
use crate::backup::backup_selected_registry_items;
use crate::error::{CoreError, CoreResult};
use crate::model::{AppEntry, AppSource, CleanupReport, LeftoverItem, LeftoverKind, RegistryHive};
use crate::scanner::exclusions::{can_remove_registration, is_safe_fs_deletion_target};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, KEY_WRITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

#[derive(Debug, Clone)]
pub struct ScanProgress {
    pub percent: u8,
    pub message: String,
}

impl ScanProgress {
    pub fn new(percent: u8, message: impl Into<String>) -> Self {
        Self {
            percent,
            message: message.into(),
        }
    }
}

pub struct ScanContext<'a> {
    pub cancel: &'a AtomicBool,
    items: Vec<LeftoverItem>,
    seen_paths: HashSet<String>,
    on_progress: &'a mut dyn FnMut(ScanProgress),
}

impl<'a> ScanContext<'a> {
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn report(&mut self, progress: ScanProgress) {
        (self.on_progress)(progress);
    }

    pub fn push_item(&mut self, mut item: LeftoverItem) {
        let dedup_key = item.display_path.to_ascii_lowercase();
        if self.seen_paths.insert(dedup_key) {
            item.id = (self.items.len() as u64) + 1;
            self.items.push(item);
        }
    }
}

/// Collects leftover candidates for one application.
pub trait LeftoverScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>);
}

/// Executes the appropriate scanner pipeline for an application and optionally
/// refines uncertain items via the configured `LeftoverAdjudicator`.
pub fn scan_leftovers(
    app: &AppEntry,
    adjudicator: Option<&dyn LeftoverAdjudicator>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(ScanProgress),
) -> CoreResult<Vec<LeftoverItem>> {
    let mut resolved;
    let portable = app.source == AppSource::Portable;
    let app = if !portable && app.install_location.is_none() {
        if let Some(location) = crate::inventory::location::resolve_install_location(app) {
            resolved = app.clone();
            resolved.install_location = Some(location);
            &resolved
        } else {
            app
        }
    } else {
        app
    };
    let mut ctx = ScanContext {
        cancel,
        items: Vec::new(),
        seen_paths: HashSet::new(),
        on_progress: &mut on_progress,
    };

    // Monitor records can also match by name. A dropped executable is not proof of identity.
    if portable {
        crate::inventory::portable::validate_entry(app)?;
    } else if !app.is_browser_pwa() && app.source != AppSource::StoreUwp {
        traced::TracedScanner.scan(app, &mut ctx);
    }

    match app.source {
        AppSource::DesktopWin32 | AppSource::Portable => {
            normal::NormalScanner.scan(app, &mut ctx);
            if !ctx.is_cancelled()
                && !app.is_browser_pwa()
                && (!portable || app.install_location.is_some())
            {
                rules::StartupAndServicesScanner.scan(app, &mut ctx);
                tasks_shell::TasksAndShellScanner.scan(app, &mut ctx);
                rules::CustomRulesScanner.scan(app, &mut ctx);
            }
        }
        AppSource::DesktopMsi => {
            normal::NormalScanner.scan(app, &mut ctx);
            if !ctx.is_cancelled() {
                msi::MsiScanner.scan(app, &mut ctx);
                if !app.is_browser_pwa() {
                    rules::StartupAndServicesScanner.scan(app, &mut ctx);
                    tasks_shell::TasksAndShellScanner.scan(app, &mut ctx);
                    rules::CustomRulesScanner.scan(app, &mut ctx);
                }
            }
        }
        AppSource::StoreUwp => {
            uwp::UwpScanner.scan(app, &mut ctx);
        }
    }

    if ctx.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let mut items = ctx.items;
    if portable {
        let verified = crate::inventory::portable::verified_app_dir(app);
        for item in &mut items {
            // Names alone cannot establish ownership of settings, services or other shared data.
            let primary =
                item.kind == LeftoverKind::Directory && item.fs_path == app.install_location;
            let exact = match item.kind {
                LeftoverKind::File => true,
                LeftoverKind::Directory => primary && verified,
                LeftoverKind::Shortcut => verified || app.install_location.is_none(),
                _ => false,
            };
            if !exact && item.risk == crate::model::RiskLevel::Safe {
                item.risk = crate::model::RiskLevel::Uncertain;
                item.selected = false;
            }
        }
    }
    if let Some(adj) = adjudicator {
        if !items.is_empty() {
            on_progress(ScanProgress::new(
                96,
                format!("Scoring candidates with {}...", adj.name()),
            ));
            adj.adjudicate(app, &mut items);
        }
    }

    on_progress(ScanProgress::new(100, "Scan complete"));
    Ok(items)
}

/// Removes only the stale Uninstall registry entry without running any uninstaller
/// or scanning files.
pub fn remove_uninstall_entry_only(app: &AppEntry) -> CoreResult<()> {
    let (Some(hive), Some(subkey)) = (app.registry_hive, app.registry_key_path.as_deref()) else {
        return Err(CoreError::Registry {
            path: app.display_name.clone(),
            message: "Application has no registry uninstall entry".into(),
        });
    };
    if !exclusions::is_uninstall_entry(subkey) {
        return Err(CoreError::Registry {
            path: subkey.into(),
            message: "Invalid uninstall entry".into(),
        });
    }
    delete_registry_key(hive, subkey)
}

pub fn remove_uninstall_entries(
    apps: &[AppEntry],
    auto_backup_registry: bool,
    cancel: &AtomicBool,
) -> CleanupReport {
    let items: Vec<_> = apps
        .iter()
        .filter_map(|app| {
            let hive = app.registry_hive?;
            let subkey = app.registry_key_path.as_deref()?;
            Some(LeftoverItem {
                id: 0,
                kind: LeftoverKind::RegistryKey,
                display_path: format!("{}\\{subkey}", hive.short_name()),
                fs_path: None,
                reg_hive: Some(hive),
                reg_subkey: Some(subkey.into()),
                reg_value_name: None,
                task_name: None,
                env_path_entry: None,
                size_bytes: None,
                reason: app.display_name.clone(),
                risk: crate::model::RiskLevel::Safe,
                selected: true,
                adjudication: None,
            })
        })
        .collect();
    delete_leftovers_cancellable("uninstall-entries", &items, auto_backup_registry, cancel)
}

/// Safely deletes user-selected leftover filesystem, registry, and Task Scheduler entries.
/// Optionally exports a native `.reg` safety backup before deleting any registry entries.
pub fn delete_selected_leftovers_with_backup(
    label: &str,
    items: &[LeftoverItem],
    auto_backup_registry: bool,
) -> CleanupReport {
    delete_leftovers_cancellable(label, items, auto_backup_registry, &AtomicBool::new(false))
}

pub fn delete_leftovers_cancellable(
    label: &str,
    items: &[LeftoverItem],
    auto_backup_registry: bool,
    cancel: &AtomicBool,
) -> CleanupReport {
    let mut report = CleanupReport::default();

    if cancel.load(Ordering::Relaxed) {
        report.cancelled = true;
        return report;
    }
    if auto_backup_registry {
        match backup_selected_registry_items(label, items) {
            Ok(path) => report.backup_reg_path = path,
            Err(error) => {
                report
                    .failed_items
                    .push(("Registry backup".into(), error.to_string()));
                return report;
            }
        }
    }

    for item in items.iter().filter(|i| i.selected) {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        if item.risk == crate::model::RiskLevel::SystemCritical {
            report
                .failed_items
                .push((item.display_path.clone(), "Refused: protected item".into()));
            continue;
        }
        match item.kind {
            LeftoverKind::Directory | LeftoverKind::File | LeftoverKind::Shortcut => {
                let Some(path) = item.fs_path.as_deref() else {
                    continue;
                };
                let directory = item.kind == LeftoverKind::Directory;
                if !is_safe_fs_deletion_target(path)
                    || uwp::active_package_path(path)
                    || (path.exists()
                        && (!crate::inventory::portable::local_target(path)
                            || path.is_dir() != directory))
                {
                    report.failed_items.push((
                        item.display_path.clone(),
                        "Refused: protected, redirected or changed target".into(),
                    ));
                    continue;
                }
                let mut queued = false;
                let result = delete_fs_path(path, directory, cancel, |target| {
                    let wide = to_wide(target);
                    unsafe {
                        MoveFileExW(
                            PCWSTR(wide.as_ptr()),
                            PCWSTR::null(),
                            MOVEFILE_DELAY_UNTIL_REBOOT,
                        )
                    }?;
                    queued = true;
                    report.scheduled_on_reboot_count += 1;
                    Ok(())
                });
                match result {
                    Ok(()) if !queued => report.removed_count += 1,
                    Ok(()) => (),
                    Err(CoreError::Cancelled) => {
                        report.cancelled = true;
                        break;
                    }
                    Err(e) => report
                        .failed_items
                        .push((item.display_path.clone(), e.to_string())),
                }
            }
            LeftoverKind::RegistryKey => {
                let (Some(hive), Some(subkey)) = (item.reg_hive, item.reg_subkey.as_deref()) else {
                    continue;
                };
                if !can_remove_registration(hive, subkey, None) {
                    report.failed_items.push((
                        item.display_path.clone(),
                        "Refused: protected OS registry subtree".into(),
                    ));
                    continue;
                }
                match delete_registry_key(hive, subkey) {
                    Ok(()) => report.removed_count += 1,
                    Err(e) => report
                        .failed_items
                        .push((item.display_path.clone(), e.to_string())),
                }
            }
            LeftoverKind::RegistryValue => {
                let (Some(hive), Some(subkey), Some(val)) = (
                    item.reg_hive,
                    item.reg_subkey.as_deref(),
                    item.reg_value_name.as_deref(),
                ) else {
                    continue;
                };
                if !can_remove_registration(hive, subkey, Some(val)) {
                    report.failed_items.push((
                        item.display_path.clone(),
                        "Refused: protected OS registry value".into(),
                    ));
                    continue;
                }
                match delete_registry_value(hive, subkey, val) {
                    Ok(()) => report.removed_count += 1,
                    Err(e) => report
                        .failed_items
                        .push((item.display_path.clone(), e.to_string())),
                }
            }
            LeftoverKind::EnvironmentPath => {
                let (Some(RegistryHive::Hkcu), Some("Environment"), Some("Path"), Some(segment)) = (
                    item.reg_hive,
                    item.reg_subkey.as_deref(),
                    item.reg_value_name.as_deref(),
                    item.env_path_entry.as_deref(),
                ) else {
                    report
                        .failed_items
                        .push((item.display_path.clone(), "Invalid user PATH entry".into()));
                    continue;
                };
                match remove_environment_path_entry(segment) {
                    Ok(()) => report.removed_count += 1,
                    Err(e) => report
                        .failed_items
                        .push((item.display_path.clone(), e.to_string())),
                }
            }
            LeftoverKind::ScheduledTask => {
                let Some(task_name) = item.task_name.as_deref() else {
                    continue;
                };
                match delete_scheduled_task(task_name) {
                    Ok(()) => report.removed_count += 1,
                    Err(e) => report
                        .failed_items
                        .push((item.display_path.clone(), e.to_string())),
                }
            }
        }
    }

    report
}

pub fn delete_selected_leftovers(items: &[LeftoverItem]) -> CleanupReport {
    delete_selected_leftovers_with_backup("cleanup", items, true)
}

fn delete_scheduled_task(task_name: &str) -> CoreResult<()> {
    let status = std::process::Command::new("schtasks.exe")
        .args(["/Delete", "/TN", task_name, "/F"])
        .status()
        .map_err(|e| CoreError::ProcessLaunch {
            command: format!("schtasks.exe /Delete /TN {task_name} /F"),
            reason: e.to_string(),
        })?;
    if !status.success() {
        return Err(CoreError::ProcessLaunch {
            command: format!("schtasks.exe /Delete /TN {task_name} /F"),
            reason: format!("Exited with status {status}"),
        });
    }
    Ok(())
}

fn delete_fs_path(
    path: &Path,
    directory: bool,
    cancel: &AtomicBool,
    mut schedule: impl FnMut(&Path) -> CoreResult<()>,
) -> CoreResult<()> {
    for attempt in 0..=20 {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        if !path.try_exists()? {
            return Ok(());
        }
        check_target(path, directory)?;
        let result = if directory {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        match result {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.try_exists()? => {
                return Ok(())
            }
            // Access denied, sharing violation or lock violation can be transient.
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) && attempt < 20 => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33 | 145)) => break,
            Err(e) => return Err(e.into()),
        }
    }

    let plan = reboot_plan(path, directory, cancel)?;
    for (target, is_dir) in plan {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        if !target.try_exists()? {
            continue;
        }
        check_target(&target, is_dir)?;
        schedule(&target)?;
    }
    Ok(())
}

fn check_target(path: &Path, directory: bool) -> CoreResult<()> {
    if !crate::inventory::portable::local_target(path) || path.is_dir() != directory {
        return Err(CoreError::ProtectedPath(path.to_owned()));
    }
    Ok(())
}

// A directory can only be removed at boot once all children have gone. Validate the
// entire remaining tree before submitting any operation to the system queue.
fn reboot_plan(
    path: &Path,
    directory: bool,
    cancel: &AtomicBool,
) -> CoreResult<Vec<(std::path::PathBuf, bool)>> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let mut pending = vec![(path.to_owned(), directory)];
    let mut plan = Vec::new();
    while let Some((target, is_dir)) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        check_target(&target, is_dir)?;
        if std::fs::symlink_metadata(&target)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0
            != 0
        {
            return Err(CoreError::ProtectedPath(target));
        }
        if is_dir {
            for entry in std::fs::read_dir(&target)? {
                if cancel.load(Ordering::Relaxed) {
                    return Err(CoreError::Cancelled);
                }
                let entry = entry?;
                pending.push((entry.path(), entry.file_type()?.is_dir()));
            }
        }
        plan.push((target, is_dir));
    }
    plan.reverse();
    Ok(plan)
}

fn delete_registry_key(hive: RegistryHive, subkey: &str) -> CoreResult<()> {
    let root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };
    let (parent_path, child_name) =
        subkey
            .rsplit_once('\\')
            .ok_or_else(|| CoreError::Registry {
                path: subkey.to_string(),
                message: "Refusing to delete top-level registry key".into(),
            })?;

    let parent_w = to_wide(parent_path);
    let child_w = to_wide(child_name);

    unsafe {
        let mut parent_hkey = HKEY::default();
        let open = RegOpenKeyExW(
            root,
            PCWSTR(parent_w.as_ptr()),
            0,
            KEY_WRITE
                | windows::Win32::System::Registry::KEY_READ
                | KEY_WOW64_64KEY
                | windows::Win32::System::Registry::REG_SAM_FLAGS(
                    windows::Win32::Storage::FileSystem::DELETE.0,
                ),
            &mut parent_hkey,
        );
        if matches!(open, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(());
        }
        if open.is_err() {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("Cannot open parent key for deletion: {:?}", open),
            });
        }
        let del = RegDeleteTreeW(parent_hkey, PCWSTR(child_w.as_ptr()));
        let _ = RegCloseKey(parent_hkey);
        if del.is_err() && del != ERROR_FILE_NOT_FOUND {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("RegDeleteTreeW failed: {:?}", del),
            });
        }
    }
    Ok(())
}

fn delete_registry_value(hive: RegistryHive, subkey: &str, value_name: &str) -> CoreResult<()> {
    let root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };
    let subkey_w = to_wide(subkey);
    let val_w = to_wide(value_name);

    unsafe {
        let mut hkey = HKEY::default();
        let open = RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut hkey,
        );
        if matches!(open, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(());
        }
        if open.is_err() {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("Cannot open key to delete value: {:?}", open),
            });
        }
        let del = RegDeleteValueW(hkey, PCWSTR(val_w.as_ptr()));
        let _ = RegCloseKey(hkey);
        if del.is_err() && del != ERROR_FILE_NOT_FOUND {
            return Err(CoreError::Registry {
                path: format!("{subkey} -> {value_name}"),
                message: format!("RegDeleteValueW failed: {:?}", del),
            });
        }
    }
    Ok(())
}

pub(crate) fn user_path() -> Option<String> {
    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::w!("Environment"),
            0,
            KEY_READ,
            &mut key,
        )
    }
    .is_err()
    {
        return None;
    }
    let raw = crate::inventory::registry::read_raw_string(key, "Path");
    unsafe {
        let _ = RegCloseKey(key);
    }
    raw.map(|(value, _)| value)
}

// Quoted directory names may themselves contain semicolons.
fn path_segments(raw: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    raw.split(move |c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ';' && !quoted
    })
}

/// Removes a single semicolon-delimited directory segment from a Windows `Path`
/// registry value (`REG_SZ` or `REG_EXPAND_SZ`) while preserving all other entries
/// and unexpanded `%VARIABLES%`, then broadcasts `WM_SETTINGCHANGE`.
fn remove_environment_path_entry(target_segment: &str) -> CoreResult<()> {
    let subkey = "Environment";
    let subkey_w = to_wide(subkey);
    unsafe {
        let mut hkey = HKEY::default();
        let open = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut hkey,
        );
        if open.is_err() {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("Cannot open environment key: {:?}", open),
            });
        }

        let result = update_path_value(hkey, target_segment);
        let _ = RegCloseKey(hkey);
        result?;
    }
    broadcast_environment_change();
    Ok(())
}

fn update_path_value(key: HKEY, segment: &str) -> CoreResult<()> {
    let error = |message: &str| CoreError::Registry {
        path: r"HKCU\Environment\Path".into(),
        message: message.into(),
    };
    let (current, kind) = crate::inventory::registry::read_raw_string(key, "Path")
        .ok_or_else(|| error("Cannot read PATH as a string"))?;
    let updated = remove_path_segment_from_list(&current, segment)
        .ok_or_else(|| error("PATH changed since the scan. Scan again."))?;
    let bytes: Vec<u8> = to_wide(updated)
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    unsafe { RegSetValueExW(key, windows::core::w!("Path"), 0, kind, Some(&bytes)) }
        .ok()
        .map_err(|_| error("Cannot update user PATH"))
}

fn normalize_path_segment(seg: &str) -> String {
    seg.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Removes matching `target_segment` from a semicolon-delimited Windows PATH string.
/// Returns `Some(updated)` if at least one entry was removed, or `None` if unchanged.
pub(crate) fn remove_path_segment_from_list(current: &str, target_segment: &str) -> Option<String> {
    let needle = normalize_path_segment(target_segment);
    if needle.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    let mut removed = false;
    for raw in path_segments(current) {
        if normalize_path_segment(raw) == needle {
            removed = true;
        } else {
            kept.push(raw);
        }
    }
    removed.then(|| kept.join(";"))
}

pub(crate) fn broadcast_environment_change() {
    let env_w = to_wide("Environment");
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(env_w.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut result),
        );
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    fn locked_file_fallback_submits_children_first_to_a_fake_queue() {
        use std::os::windows::fs::OpenOptionsExt;
        let root =
            std::env::temp_dir().join(format!("thisuninstaller-locked-{}", std::process::id()));
        let sub = root.join("bin");
        let file = sub.join("fixture.txt");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&file, b"fixture").unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&file)
            .unwrap();
        let mut queue = Vec::new();
        let result = delete_fs_path(&root, true, &AtomicBool::new(false), |target| {
            queue.push(target.to_owned());
            Ok(())
        });
        drop(lock);
        let preserved = file.is_file();
        std::fs::remove_dir_all(&root).unwrap();
        result.unwrap();
        assert!(preserved);
        assert_eq!(queue, [file, sub, root]);
    }

    #[test]
    fn reboot_plan_validates_targets_and_orders_children_before_parents() {
        let root =
            std::env::temp_dir().join(format!("thisuninstaller-plan-{}", std::process::id()));
        let sub = root.join("bin");
        let file = sub.join("fixture.txt");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&file, b"test").unwrap();
        let cancel = AtomicBool::new(false);
        let plan = reboot_plan(&root, true, &cancel).unwrap();
        assert_eq!(plan, [(file, false), (sub, true), (root.clone(), true)]);
        assert!(matches!(
            reboot_plan(&root, false, &cancel),
            Err(CoreError::ProtectedPath(_))
        ));
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(
            reboot_plan(&root, true, &cancel),
            Err(CoreError::Cancelled)
        ));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn path_update_preserves_registry_type_empty_segments_and_neighboring_directories() {
        use windows::Win32::System::Registry::{
            RegCreateKeyExW, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ,
        };
        let name = format!(r"Software\ThisUninstallerPathTest-{}", std::process::id());
        let key_name = to_wide(&name);
        let mut key = HKEY::default();
        let mut disposition = Default::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_name.as_ptr()),
                0,
                windows::core::PWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
                None,
                &mut key,
                Some(&mut disposition),
            )
            .ok()
            .unwrap();
            assert_eq!(
                disposition,
                windows::Win32::System::Registry::REG_CREATED_NEW_KEY
            );
            let item = LeftoverItem {
                id: 1,
                kind: LeftoverKind::EnvironmentPath,
                display_path: format!(r"HKCU\{name}\Path"),
                reg_hive: Some(RegistryHive::Hkcu),
                reg_subkey: Some(name.clone()),
                reg_value_name: Some("Path".into()),
                env_path_entry: Some(r"%LOCALAPPDATA%\Programs\Test".into()),
                fs_path: None,
                task_name: None,
                size_bytes: None,
                reason: "test".into(),
                selected: true,
                risk: crate::model::RiskLevel::Uncertain,
                adjudication: None,
            };
            for kind in [REG_SZ, REG_EXPAND_SZ] {
                let original = r#";C:\A;;"%LOCALAPPDATA%\Programs\Test\";%LOCALAPPDATA%\Programs\TestNew;C:\Tést;"#;
                let bytes: Vec<u8> = to_wide(original)
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect();
                RegSetValueExW(key, windows::core::w!("Path"), 0, kind, Some(&bytes))
                    .ok()
                    .unwrap();
                RegSetValueExW(key, windows::core::w!("Unrelated"), 0, kind, Some(&bytes))
                    .ok()
                    .unwrap();
                let backup =
                    backup_selected_registry_items("path-test", std::slice::from_ref(&item))
                        .unwrap()
                        .unwrap();
                RegDeleteValueW(key, windows::core::w!("Unrelated"))
                    .ok()
                    .unwrap();
                update_path_value(key, r"%LOCALAPPDATA%\Programs\Test").unwrap();
                assert!(update_path_value(key, r"C:\no-longer-here").is_err());
                assert_eq!(
                    crate::inventory::registry::read_raw_string(key, "Path"),
                    Some((
                        r";C:\A;;%LOCALAPPDATA%\Programs\TestNew;C:\Tést;".into(),
                        kind
                    ))
                );
                crate::backup::restore_backup(&backup).unwrap();
                std::fs::remove_file(backup).unwrap();
                assert_eq!(
                    crate::inventory::registry::read_raw_string(key, "Path"),
                    Some((original.into(), kind))
                );
                assert!(crate::inventory::registry::read_raw_string(key, "Unrelated").is_none());
            }
            RegCloseKey(key).ok().unwrap();
        }
        delete_registry_key(RegistryHive::Hkcu, &name).unwrap();
    }

    #[test]
    fn path_segment_removal_preserves_unexpanded_variables_and_other_entries() {
        let quoted = r#""D:\One;C:\Two";C:\Two;C:\Three"#;
        assert_eq!(
            remove_path_segment_from_list(quoted, r"C:\Two").as_deref(),
            Some(r#""D:\One;C:\Two";C:\Three"#)
        );
        let current = r"%USERPROFILE%\.cargo\bin;C:\Users\Demo\AppData\Local\Programs\ExampleApp\;C:\Tools\bin";
        let updated = remove_path_segment_from_list(
            current,
            r"C:\Users\Demo\AppData\Local\Programs\ExampleApp",
        )
        .expect("segment should be removed");
        assert_eq!(updated, r"%USERPROFILE%\.cargo\bin;C:\Tools\bin");
        assert!(remove_path_segment_from_list(&updated, r"C:\NotPresent").is_none());
    }

    #[test]
    fn cancellation_leaves_pending_file_and_retry_removes_it() {
        let dir = std::env::temp_dir().join(format!("thisuninstaller-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.txt");
        std::fs::write(&path, b"fixture").unwrap();
        let item = LeftoverItem {
            id: 1,
            kind: LeftoverKind::File,
            display_path: path.display().to_string(),
            fs_path: Some(path.clone()),
            reg_hive: None,
            reg_subkey: None,
            reg_value_name: None,
            task_name: None,
            env_path_entry: None,
            size_bytes: Some(7),
            reason: "test file".into(),
            risk: crate::model::RiskLevel::Safe,
            selected: true,
            adjudication: None,
        };
        let cancel = AtomicBool::new(true);
        let report =
            delete_leftovers_cancellable("test", std::slice::from_ref(&item), false, &cancel);
        assert!(report.cancelled && path.is_file());
        cancel.store(false, Ordering::Relaxed);
        let mut protected = item.clone();
        protected.risk = crate::model::RiskLevel::SystemCritical;
        let report = delete_leftovers_cancellable("test", &[protected], false, &cancel);
        assert_eq!(report.failed_items.len(), 1);
        assert!(path.is_file());
        let mut changed = item.clone();
        changed.kind = LeftoverKind::Directory;
        let report = delete_leftovers_cancellable("test", &[changed], false, &cancel);
        assert_eq!(report.failed_items.len(), 1);
        assert!(path.is_file());
        let report = delete_leftovers_cancellable("test", &[item], false, &cancel);
        assert_eq!(report.removed_count, 1, "{:?}", report.failed_items);
        assert!(!path.exists());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn removes_only_the_named_registry_subtree() {
        use std::process::Command;
        let root = format!(r"Software\ThisUninstallerTests-{}", std::process::id());
        let target = format!(r"{root}\RemoveMe");
        let keep = format!(r"{root}\KeepMe");
        let status = |args: &[&str]| {
            Command::new("reg.exe")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(status(&[
            "add",
            &format!(r"HKCU\{target}\Nested"),
            "/v",
            "Test",
            "/d",
            "fixture",
            "/f"
        ]));
        assert!(status(&["add", &format!(r"HKCU\{keep}"), "/f"]));
        let removed = delete_registry_key(RegistryHive::Hkcu, &target);
        let missing = !status(&["query", &format!(r"HKCU\{target}")]);
        let kept = status(&["query", &format!(r"HKCU\{keep}")]);
        let _ = status(&["delete", &format!(r"HKCU\{root}"), "/f"]);
        assert!(removed.is_ok() && missing && kept, "{removed:?}");
    }
}
