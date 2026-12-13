use crate::inventory::location::normalize_path_str;
use crate::inventory::registry::read_reg_string;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::enum_subkeys;
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY,
};

/// Deep scanner for Windows Task Scheduler tasks (`C:\Windows\System32\Tasks`) and
/// Explorer Shell Extensions (`ContextMenuHandlers` / `ShellIconOverlayIdentifiers`)
/// whose target executable or InprocServer32 DLL lives inside the uninstalled app's
/// `InstallLocation`.
pub struct TasksAndShellScanner;

impl LeftoverScanner for TasksAndShellScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        let Some(loc) = app.install_location.as_deref() else {
            return;
        };
        let loc_norm = normalize_path_str(loc);
        if !loc.is_absolute()
            || loc_norm.len() <= 6
            || crate::inventory::location::is_generic_or_protected_dir(loc)
        {
            return;
        }
        let loc_prefix = format!("{loc_norm}\\");

        ctx.report(ScanProgress::new(
            93,
            "Scanning Task Scheduler and Shell Extensions...",
        ));
        if !ctx.is_cancelled() {
            scan_scheduled_tasks(&loc_prefix, ctx);
        }
        if !ctx.is_cancelled() {
            scan_shell_extensions(&loc_prefix, ctx);
        }
    }
}

fn scan_scheduled_tasks(loc_prefix: &str, ctx: &mut ScanContext<'_>) {
    let win_dir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let tasks_root = win_dir.join("System32").join("Tasks");
    if !tasks_root.is_dir() {
        return;
    }

    let _scope = crate::winrt::WinRtScope::enter();
    walk_tasks_dir(&tasks_root, "", loc_prefix, 0, ctx);
}

// Removing a task also removes its other actions. Require exactly one direct executable.
fn task_executable_matches(xml: &str, loc_prefix: &str) -> bool {
    let Ok(doc) = crate::winrt::load_xml(xml) else {
        return false;
    };
    let query = windows::core::HSTRING::from(
        "/*[local-name()='Task' and count(*[local-name()='Actions']/*)=1]/*[local-name()='Actions']/*[local-name()='Exec']/*[local-name()='Command']",
    );
    doc.SelectSingleNode(&query)
        .and_then(|node| node.InnerText())
        .is_ok_and(|cmd| {
            super::registry_traces::app_path_matches(
                &cmd.to_string(),
                loc_prefix.trim_end_matches('\\'),
            )
        })
}

#[test]
fn tasks_with_unrelated_actions_or_arguments_require_review() {
    let _scope = crate::winrt::WinRtScope::enter();
    let prefix = r"c:\apps\editor\";
    let action = r"<Exec><Command>C:\Apps\Editor\update.exe</Command></Exec>";
    let matches = |actions: &str| {
        task_executable_matches(
            &format!(r#"<Task xmlns="urn:task"><Actions>{actions}</Actions></Task>"#),
            prefix,
        )
    };
    assert!(matches(action));
    assert!(!matches(&format!("{action}<ComHandler/>")));
    assert!(!matches(
        r"<Exec><Command>other.exe</Command><Arguments>C:\Apps\Editor\update.exe</Arguments></Exec>"
    ));
}

fn walk_tasks_dir(
    dir: &Path,
    rel_prefix: &str,
    loc_prefix: &str,
    depth: usize,
    ctx: &mut ScanContext<'_>,
) {
    if depth > 4 || ctx.is_cancelled() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        if ctx.is_cancelled() {
            return;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let task_rel = format!("{rel_prefix}\\{name}");

        if path.is_dir() {
            // Skip core Microsoft Windows scheduled tasks subtree for speed & safety.
            if task_rel.eq_ignore_ascii_case(r"\Microsoft\Windows") {
                continue;
            }
            walk_tasks_dir(&path, &task_rel, loc_prefix, depth + 1, ctx);
            continue;
        }

        if let Some(xml) = read_task_xml(&path) {
            let references_path = xml
                .replace('/', "\\")
                .to_ascii_lowercase()
                .contains(loc_prefix);
            // XML entities may encode part of the directory name.
            if !references_path && !xml.contains('&') {
                continue;
            }
            let owned = task_executable_matches(&xml, loc_prefix);
            if owned || references_path {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::ScheduledTask,
                    display_path: format!("Task Scheduler: {task_rel}"),
                    fs_path: None,
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: Some(task_rel),
                    env_path_entry: None,
                    size_bytes: None,
                    reason: if owned {
                        "Scheduled task executing binary inside install directory"
                    } else {
                        "Scheduled task references install directory"
                    }
                    .into(),
                    risk: if owned {
                        RiskLevel::Safe
                    } else {
                        RiskLevel::Uncertain
                    },
                    selected: owned,
                    adjudication: None,
                });
            }
        }
    }
}

/// Decodes Windows Task Scheduler XML files (typically UTF-16LE with BOM, or UTF-8).
fn read_task_xml(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > 256 * 1024 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        Some(String::from_utf16_lossy(&units))
    } else {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

pub(super) const HANDLER_ROOTS: &[&str] = &[
    r"SOFTWARE\Classes\*\shellex\ContextMenuHandlers",
    r"SOFTWARE\Classes\Directory\shellex\ContextMenuHandlers",
    r"SOFTWARE\Classes\Directory\Background\shellex\ContextMenuHandlers",
    r"SOFTWARE\Classes\Folder\shellex\ContextMenuHandlers",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\ShellIconOverlayIdentifiers",
];

fn scan_shell_extensions(loc_prefix: &str, ctx: &mut ScanContext<'_>) {
    let mut matched_clsids = HashSet::new();

    for &root_path in HANDLER_ROOTS {
        if ctx.is_cancelled() {
            return;
        }
        for handler_name in enum_subkeys(HKEY_LOCAL_MACHINE, root_path, KEY_READ | KEY_WOW64_64KEY)
        {
            if ctx.is_cancelled() {
                return;
            }
            let handler_key = format!(r"{root_path}\{handler_name}");
            let Some(clsid) = read_key_string(HKEY_LOCAL_MACHINE, &handler_key, "").filter(|s| {
                s.len() == 38
                    && s.starts_with('{')
                    && s.ends_with('}')
                    && crate::inventory::registry::msi_guid_to_compressed(s).is_some()
            }) else {
                continue;
            };

            let inproc_key = format!(r"SOFTWARE\Classes\CLSID\{clsid}\InprocServer32");
            let Some(dll_path) = read_key_string(HKEY_LOCAL_MACHINE, &inproc_key, "") else {
                continue;
            };

            let dll_norm = dll_path
                .trim()
                .trim_matches('"')
                .replace('/', "\\")
                .to_ascii_lowercase();
            if dll_norm.starts_with(loc_prefix)
                && !dll_norm.contains(r"\..\")
                && dll_norm.ends_with(".dll")
            {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryKey,
                    display_path: format!("HKLM\\{handler_key}"),
                    fs_path: None,
                    reg_hive: Some(RegistryHive::Hklm),
                    reg_subkey: Some(handler_key),
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: None,
                    reason: format!("Explorer shell extension handler ({handler_name})"),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });

                if matched_clsids.insert(clsid.to_ascii_uppercase()) {
                    let clsid_key = format!(r"SOFTWARE\Classes\CLSID\{clsid}");
                    ctx.push_item(LeftoverItem {
                        id: 0,
                        kind: LeftoverKind::RegistryKey,
                        display_path: format!("HKLM\\{clsid_key}"),
                        fs_path: None,
                        reg_hive: Some(RegistryHive::Hklm),
                        reg_subkey: Some(clsid_key),
                        reg_value_name: None,
                        task_name: None,
                        env_path_entry: None,
                        size_bytes: None,
                        reason: format!("Orphaned shell extension COM CLSID ({dll_path})"),
                        risk: RiskLevel::Uncertain,
                        selected: false,
                        adjudication: None,
                    });
                }
            }
        }
    }
}

pub(super) fn read_key_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(w.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    }
    .is_err()
    {
        return None;
    }
    let val = read_reg_string(hkey, name);
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    val
}
