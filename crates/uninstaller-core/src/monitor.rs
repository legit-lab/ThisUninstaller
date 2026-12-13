use crate::error::{CoreError, CoreResult};
use crate::inventory::location::{is_generic_or_protected_dir, normalize_path_str};
use crate::inventory::registry::load_registry_apps;
use crate::inventory::shortcut::collect_shortcut_paths;
use crate::model::{AppEntry, RegistryHive};
use crate::process::tracker::{snapshot_all_pids, wait_for_process_and_children, ProcessWaitOptions};
use crate::scanner::exclusions::is_excluded_registry_subkey;
use crate::scanner::normal::enum_subkeys;
use crate::shell::to_wide;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION_ADDED, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Persisted installation trace recorded by the Install Monitor (`CTracedOnlyItem` equivalent).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TracedInstallLog {
    pub id: String,
    pub app_name: String,
    pub installer_path: PathBuf,
    pub recorded_unix_secs: u64,
    pub uninstall_app_ids: Vec<String>,
    pub created_dirs: Vec<PathBuf>,
    pub created_shortcuts: Vec<PathBuf>,
    pub created_registry_keys: Vec<(RegistryHive, String)>,
}

pub fn traces_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("thisuninstaller").join("traces")
}

/// Loads all saved installation traces from disk.
pub fn load_all_traces() -> Vec<TracedInstallLog> {
    let dir = traces_dir();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            let bytes = fs::read(&p).ok()?;
            serde_json::from_slice::<TracedInstallLog>(&bytes).ok()
        })
        .collect()
}

/// Marks applications in `apps` that have a recorded Install Monitor trace.
pub fn annotate_traced_apps(apps: &mut [AppEntry]) {
    let traces = load_all_traces();
    if traces.is_empty() {
        return;
    }
    for app in apps {
        if find_matching_trace(app, &traces).is_some() {
            app.is_traced = true;
        }
    }
}

pub fn find_trace_for_app(app: &AppEntry) -> Option<TracedInstallLog> {
    let traces = load_all_traces();
    find_matching_trace(app, &traces).cloned()
}

fn find_matching_trace<'a>(
    app: &AppEntry,
    traces: &'a [TracedInstallLog],
) -> Option<&'a TracedInstallLog> {
    traces.iter().find(|t| {
        t.uninstall_app_ids.iter().any(|id| id == &app.id)
            || t.app_name.eq_ignore_ascii_case(&app.display_name)
    })
}

struct SystemSnapshot {
    app_ids: HashSet<String>,
    top_dirs: HashSet<String>,
    shortcuts: HashSet<String>,
    hkcu_software: HashSet<String>,
    hklm_software64: HashSet<String>,
    hklm_software32: HashSet<String>,
}

impl SystemSnapshot {
    fn capture() -> Self {
        let app_ids = load_registry_apps(true)
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.id)
            .collect();

        let mut top_dirs = HashSet::new();
        for root in monitored_fs_roots() {
            if let Ok(entries) = fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        top_dirs.insert(normalize_path_str(&p));
                    }
                }
            }
        }

        let shortcuts = collect_shortcut_paths()
            .into_iter()
            .map(|p| normalize_path_str(&p))
            .collect();

        let hkcu_software = enum_subkeys(HKEY_CURRENT_USER, "Software", KEY_READ)
            .into_iter()
            .map(|k| k.to_ascii_lowercase())
            .collect();
        let hklm_software64 =
            enum_subkeys(HKEY_LOCAL_MACHINE, "SOFTWARE", KEY_READ | KEY_WOW64_64KEY)
                .into_iter()
                .map(|k| k.to_ascii_lowercase())
                .collect();
        let hklm_software32 = enum_subkeys(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node",
            KEY_READ | KEY_WOW64_32KEY,
        )
        .into_iter()
        .map(|k| k.to_ascii_lowercase())
        .collect();

        Self {
            app_ids,
            top_dirs,
            shortcuts,
            hkcu_software,
            hklm_software64,
            hklm_software32,
        }
    }
}

fn monitored_fs_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Some(v) = std::env::var_os(var) {
            let p = PathBuf::from(v);
            if p.is_dir() {
                roots.push(p);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let progs = PathBuf::from(local).join("Programs");
        if progs.is_dir() {
            roots.push(progs);
        }
    }
    roots
}

/// Launches `installer_path` under real-time monitoring (Pre/Post snapshot diff +
/// live Win32 `ReadDirectoryChangesW` watchers + recursive process-tree wait) and
/// persists a `TracedInstallLog` for exact future uninstallation.
pub fn run_monitored_install(
    installer_path: &Path,
    cancel: &AtomicBool,
    mut on_status: impl FnMut(String),
) -> CoreResult<TracedInstallLog> {
    if !installer_path.is_file() {
        return Err(CoreError::ProcessLaunch {
            command: installer_path.display().to_string(),
            reason: "Installer file does not exist".into(),
        });
    }

    on_status("Capturing pre-install system snapshot...".into());
    let pre = SystemSnapshot::capture();
    let baseline_pids = snapshot_all_pids();

    // Start live `ReadDirectoryChangesW` watchers on core install/data roots.
    let stop_watch = Arc::new(AtomicBool::new(false));
    let live_created_dirs: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    for root in monitored_fs_roots() {
        spawn_dir_change_watcher(root, stop_watch.clone(), live_created_dirs.clone());
    }

    on_status(format!(
        "Running installer {} and tracking changes...",
        installer_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("setup")
    ));

    let verb_w = to_wide("open");
    let file_w = to_wide(installer_path);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    if unsafe { ShellExecuteExW(&mut sei) }.is_err() {
        stop_watch.store(true, Ordering::Relaxed);
        return Err(CoreError::ProcessLaunch {
            command: installer_path.display().to_string(),
            reason: "ShellExecuteExW failed to launch installer".into(),
        });
    }

    let process = sei.hProcess;
    if !process.is_invalid() {
        let pid = unsafe { windows::Win32::System::Threading::GetProcessId(process) };
        let no_skip = AtomicBool::new(false);
        let opts = ProcessWaitOptions {
            install_location: None,
            baseline_pids: &baseline_pids,
            track_children: true,
            cancel,
            skip_wait: &no_skip,
            force_terminate_on_cancel: false,
        };
        let waited = wait_for_process_and_children(pid, Some(process), &opts);
        unsafe {
            let _ = CloseHandle(process);
        }
        if let Err(error) = waited {
            stop_watch.store(true, Ordering::Relaxed);
            return Err(error.into());
        }
    }

    stop_watch.store(true, Ordering::Relaxed);
    on_status("Computing post-install diff...".into());

    // Diff newly registered applications.
    let post_apps = load_registry_apps(true).unwrap_or_default();
    let new_apps: Vec<AppEntry> = post_apps
        .into_iter()
        .filter(|a| !pre.app_ids.contains(&a.id))
        .collect();

    let app_name = new_apps
        .first()
        .map(|a| a.display_name.clone())
        .unwrap_or_else(|| {
            installer_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Monitored App")
                .to_string()
        });

    let uninstall_app_ids: Vec<String> = new_apps.iter().map(|a| a.id.clone()).collect();

    // Diff newly created top-level directories + live ReadDirectoryChangesW directories.
    let mut created_dirs_set = HashSet::new();
    for root in monitored_fs_roots() {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && !is_generic_or_protected_dir(&p) {
                    let norm = normalize_path_str(&p);
                    if !pre.top_dirs.contains(&norm) {
                        created_dirs_set.insert(p);
                    }
                }
            }
        }
    }
    if let Ok(guard) = live_created_dirs.lock() {
        for p in guard.iter() {
            if p.is_dir() && !is_generic_or_protected_dir(p) {
                created_dirs_set.insert(p.clone());
            }
        }
    }
    for a in &new_apps {
        if let Some(loc) = &a.install_location {
            if loc.is_dir() && !is_generic_or_protected_dir(loc) {
                created_dirs_set.insert(loc.clone());
            }
        }
    }

    // Diff newly created Start Menu & Desktop shortcuts.
    let created_shortcuts: Vec<PathBuf> = collect_shortcut_paths()
        .into_iter()
        .filter(|p| !pre.shortcuts.contains(&normalize_path_str(p)))
        .collect();

    // Diff newly created Software registry keys.
    let mut created_registry_keys = Vec::new();
    for k in enum_subkeys(HKEY_CURRENT_USER, "Software", KEY_READ) {
        if !pre.hkcu_software.contains(&k.to_ascii_lowercase()) {
            let full = format!("Software\\{k}");
            if !is_excluded_registry_subkey(&full) {
                created_registry_keys.push((RegistryHive::Hkcu, full));
            }
        }
    }
    for k in enum_subkeys(HKEY_LOCAL_MACHINE, "SOFTWARE", KEY_READ | KEY_WOW64_64KEY) {
        if !pre.hklm_software64.contains(&k.to_ascii_lowercase()) {
            let full = format!("SOFTWARE\\{k}");
            if !is_excluded_registry_subkey(&full) {
                created_registry_keys.push((RegistryHive::Hklm, full));
            }
        }
    }
    for k in enum_subkeys(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\WOW6432Node",
        KEY_READ | KEY_WOW64_32KEY,
    ) {
        if !pre.hklm_software32.contains(&k.to_ascii_lowercase()) {
            let full = format!(r"SOFTWARE\WOW6432Node\{k}");
            if !is_excluded_registry_subkey(&full) {
                created_registry_keys.push((RegistryHive::Hklm, full));
            }
        }
    }

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let safe_id: String = app_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(32)
        .collect();

    let log = TracedInstallLog {
        id: format!("{ts}_{safe_id}"),
        app_name,
        installer_path: installer_path.to_path_buf(),
        recorded_unix_secs: ts,
        uninstall_app_ids,
        created_dirs: created_dirs_set.into_iter().collect(),
        created_shortcuts,
        created_registry_keys,
    };

    let dir = traces_dir();
    fs::create_dir_all(&dir)?;
    let out_path = dir.join(format!("{}.json", log.id));
    fs::write(&out_path, serde_json::to_vec_pretty(&log)?)?;

    Ok(log)
}

fn spawn_dir_change_watcher(
    root: PathBuf,
    stop: Arc<AtomicBool>,
    recorded: Arc<Mutex<HashSet<PathBuf>>>,
) {
    std::thread::Builder::new()
        .name("install-dir-watch".into())
        .spawn(move || {
            let root_w = to_wide(&root);
            let Ok(handle) = (unsafe {
                CreateFileW(
                    PCWSTR(root_w.as_ptr()),
                    FILE_LIST_DIRECTORY.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS,
                    None,
                )
            }) else {
                return;
            };
            if handle.is_invalid() {
                return;
            }

            let mut buf = vec![0u8; 32 * 1024];
            let mut returned = 0u32;

            while !stop.load(Ordering::Relaxed) {
                let ok = unsafe {
                    ReadDirectoryChangesW(
                        handle,
                        buf.as_mut_ptr().cast(),
                        buf.len() as u32,
                        false, // Watch top-level creations cleanly without noise
                        FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_FILE_NAME,
                        Some(&mut returned),
                        None,
                        None,
                    )
                };
                if ok.is_err() || returned == 0 || stop.load(Ordering::Relaxed) {
                    break;
                }

                let mut offset = 0usize;
                while offset < returned as usize {
                    let info = unsafe {
                        &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION)
                    };
                    if info.Action == FILE_ACTION_ADDED {
                        let name_len = (info.FileNameLength as usize) / 2;
                        let name_slice = unsafe {
                            std::slice::from_raw_parts(info.FileName.as_ptr(), name_len)
                        };
                        let rel = String::from_utf16_lossy(name_slice);
                        let full = root.join(rel);
                        if full.is_dir() {
                            if let Ok(mut guard) = recorded.lock() {
                                guard.insert(full);
                            }
                        }
                    }
                    if info.NextEntryOffset == 0 {
                        break;
                    }
                    offset += info.NextEntryOffset as usize;
                }
            }

            unsafe {
                let _ = CloseHandle(handle);
            }
        })
        .ok();
}
