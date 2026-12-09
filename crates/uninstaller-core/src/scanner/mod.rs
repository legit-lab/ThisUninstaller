pub mod exclusions;
pub mod msi;
pub mod normal;
pub mod rules;
pub mod tasks_shell;
pub mod traced;
pub mod uwp;

use crate::adjudicator::LeftoverAdjudicator;
use crate::backup::backup_selected_registry_items;
use crate::error::{CoreError, CoreResult};
use crate::model::{
    AppEntry, AppSource, CleanupReport, LeftoverItem, LeftoverKind, RegistryHive,
};
use crate::scanner::exclusions::{is_excluded_registry_subkey, is_safe_fs_deletion_target};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, KEY_WRITE,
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

/// Strategy trait modeled on `CScannerAbstract`.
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
    let app = if app.install_location.is_none() {
        if let Some(location) = crate::inventory::location::resolve_install_location(app) {
            resolved = app.clone();
            resolved.install_location = Some(location);
            &resolved
        } else { app }
    } else { app };
    let mut ctx = ScanContext {
        cancel,
        items: Vec::new(),
        seen_paths: HashSet::new(),
        on_progress: &mut on_progress,
    };

    // Always start with exact Install Monitor traces if recorded.
    traced::TracedScanner.scan(app, &mut ctx);

    match app.source {
        AppSource::DesktopWin32 => {
            normal::NormalScanner.scan(app, &mut ctx);
            if !ctx.is_cancelled() && !app.is_browser_pwa() {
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
/// or scanning files (Geek's `Remove Entry` action).
pub fn remove_uninstall_entry_only(app: &AppEntry) -> CoreResult<()> {
    let (Some(hive), Some(subkey)) = (app.registry_hive, app.registry_key_path.as_deref()) else {
        return Err(CoreError::Registry {
            path: app.display_name.clone(),
            message: "Application has no registry uninstall entry".into(),
        });
    };
    delete_registry_key(hive, subkey)
}

pub fn remove_uninstall_entries(
    apps: &[AppEntry],
    auto_backup_registry: bool,
    cancel: &AtomicBool,
) -> CleanupReport {
    let items: Vec<_> = apps.iter().filter_map(|app| {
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
            size_bytes: None,
            reason: app.display_name.clone(),
            risk: crate::model::RiskLevel::Safe,
            selected: true,
            adjudication: None,
        })
    }).collect();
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
                report.failed_items.push(("Registry backup".into(), error.to_string()));
                return report;
            }
        }
    }

    for item in items.iter().filter(|i| i.selected) {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match item.kind {
            LeftoverKind::Directory | LeftoverKind::File | LeftoverKind::Shortcut => {
                let Some(path) = item.fs_path.as_deref() else {
                    continue;
                };
                if !is_safe_fs_deletion_target(path) {
                    report.failed_items.push((
                        item.display_path.clone(),
                        "Refused: protected system directory".into(),
                    ));
                    continue;
                }
                match delete_fs_path(path) {
                    Ok(FsDeleteOutcome::Removed) => report.removed_count += 1,
                    Ok(FsDeleteOutcome::ScheduledOnReboot) => {
                        report.scheduled_on_reboot_count += 1;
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
                let lower = subkey.to_ascii_lowercase();
                let is_allowed_special = lower.contains(r"\currentversion\uninstall\")
                    || lower.contains(r"\installer\userdata\")
                    || lower.contains(r"\appmodel\repository\packages\")
                    || lower.contains(r"\shellex\")
                    || lower.contains(r"classes\clsid\")
                    || lower.contains(r"currentcontrolset\services\");
                if !is_allowed_special && is_excluded_registry_subkey(subkey) {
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
                match delete_registry_value(hive, subkey, val) {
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

enum FsDeleteOutcome {
    Removed,
    ScheduledOnReboot,
}

fn delete_fs_path(path: &Path) -> CoreResult<FsDeleteOutcome> {
    if !path.exists() {
        return Ok(FsDeleteOutcome::Removed);
    }
    let res = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if res.is_ok() {
        return Ok(FsDeleteOutcome::Removed);
    }

    // Fallback: schedule deletion on next reboot (`MoveFileExW` with NULL destination).
    let path_w = to_wide(path);
    let scheduled = unsafe {
        MoveFileExW(
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    };
    if scheduled.is_ok() {
        Ok(FsDeleteOutcome::ScheduledOnReboot)
    } else {
        Err(CoreError::Io(res.unwrap_err()))
    }
}

fn delete_registry_key(hive: RegistryHive, subkey: &str) -> CoreResult<()> {
    let root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };
    let (parent_path, child_name) = subkey.rsplit_once('\\').ok_or_else(|| CoreError::Registry {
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
            KEY_WRITE | windows::Win32::System::Registry::KEY_READ | KEY_WOW64_64KEY
                | windows::Win32::System::Registry::REG_SAM_FLAGS(windows::Win32::Storage::FileSystem::DELETE.0),
            &mut parent_hkey,
        );
        if open.is_err() {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("Cannot open parent key for deletion: {:?}", open),
            });
        }
        let del = RegDeleteTreeW(parent_hkey, PCWSTR(child_w.as_ptr()));
        let _ = RegCloseKey(parent_hkey);
        if del.is_err() {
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
        if open.is_err() {
            return Err(CoreError::Registry {
                path: subkey.to_string(),
                message: format!("Cannot open key to delete value: {:?}", open),
            });
        }
        let del = RegDeleteValueW(hkey, PCWSTR(val_w.as_ptr()));
        let _ = RegCloseKey(hkey);
        if del.is_err() {
            return Err(CoreError::Registry {
                path: format!("{subkey} -> {value_name}"),
                message: format!("RegDeleteValueW failed: {:?}", del),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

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
            size_bytes: Some(7),
            reason: "test file".into(),
            risk: crate::model::RiskLevel::Safe,
            selected: true,
            adjudication: None,
        };
        let cancel = AtomicBool::new(true);
        let report = delete_leftovers_cancellable("test", std::slice::from_ref(&item), false, &cancel);
        assert!(report.cancelled && path.is_file());
        cancel.store(false, Ordering::Relaxed);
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
        let status = |args: &[&str]| Command::new("reg.exe").args(args).output().unwrap().status.success();
        assert!(status(&["add", &format!(r"HKCU\{target}\Nested"), "/v", "Test", "/d", "fixture", "/f"]));
        assert!(status(&["add", &format!(r"HKCU\{keep}"), "/f"]));
        let removed = delete_registry_key(RegistryHive::Hkcu, &target);
        let missing = !status(&["query", &format!(r"HKCU\{target}")]);
        let kept = status(&["query", &format!(r"HKCU\{keep}")]);
        let _ = status(&["delete", &format!(r"HKCU\{root}"), "/f"]);
        assert!(removed.is_ok() && missing && kept, "{removed:?}");
    }
}
