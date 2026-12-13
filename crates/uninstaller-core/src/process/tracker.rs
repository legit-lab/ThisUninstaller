use crate::inventory::location::normalize_path_str;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

#[derive(Debug, Clone)]
pub struct BlockingProcess {
    pub pid: u32,
    pub name: String,
    pub image_path: PathBuf,
}

/// Finds running processes whose executable lives inside `install_dir`, so the user
/// can cleanly close/terminate locked processes before removing leftover folders.
pub fn find_blocking_processes(install_dir: &Path) -> Vec<BlockingProcess> {
    let norm = normalize_path_str(install_dir);
    if norm.len() <= 3 {
        return Vec::new();
    }
    let prefix = format!("{norm}\\");
    let my_pid = std::process::id();

    enumerate_processes()
        .into_iter()
        .filter(|p| p.pid != my_pid)
        .filter_map(|p| {
            let img = p.image_path?;
            if normalize_path_str(&img).starts_with(&prefix) {
                let name = img
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("process")
                    .to_string();
                Some(BlockingProcess {
                    pid: p.pid,
                    name,
                    image_path: img,
                })
            } else {
                None
            }
        })
        .collect()
}

/// Terminates the specified PIDs and waits briefly for handles to release.
pub fn terminate_processes(pids: &[u32]) -> usize {
    let mut terminated = 0;
    for &pid in pids {
        if let Ok(handle) =
            unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }
        {
            if unsafe { TerminateProcess(handle, 1) }.is_ok() {
                let _ = unsafe { WaitForSingleObject(handle, 1500) };
                terminated += 1;
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
    terminated
}

#[derive(Debug, Clone)]
struct RunningProcess {
    pid: u32,
    parent_pid: u32,
    image_path: Option<PathBuf>,
}

/// Captures all currently running PIDs so the process tracker never mistakes
/// pre-existing processes (such as an already-open browser) for newly spawned
/// uninstaller children.
pub fn snapshot_all_pids() -> HashSet<u32> {
    enumerate_processes().into_iter().map(|p| p.pid).collect()
}

/// Configuration for `wait_for_process_and_children`.
pub struct ProcessWaitOptions<'a> {
    pub install_location: Option<&'a Path>,
    pub baseline_pids: &'a HashSet<u32>,
    pub track_children: bool,
    pub cancel: &'a AtomicBool,
    pub skip_wait: &'a AtomicBool,
    pub force_terminate_on_cancel: bool,
}

/// Waits for the uninstall process and its descendants.
///
/// Many Windows uninstallers (NSIS, Inno Setup, Squirrel) copy a helper into `%TEMP%`,
/// spawn it, and exit immediately. Waiting only on the initial handle triggers leftover
/// scanning too early. This tracker waits for the root process, then recursively tracks
/// newly spawned child processes and orphaned `%TEMP%`/install-directory helpers — while
/// strictly ignoring any process that was already running in `baseline_pids` before launch.
pub fn wait_for_process_and_children(
    root_pid: u32,
    root_handle: Option<HANDLE>,
    opts: &ProcessWaitOptions<'_>,
) -> std::io::Result<()> {
    let mut visited = HashSet::new();
    let norm_install = opts.install_location.map(normalize_path_str);

    wait_recursive(
        root_pid,
        root_handle,
        norm_install.as_deref(),
        opts,
        &mut visited,
    )
}

fn wait_recursive(
    pid: u32,
    provided_handle: Option<HANDLE>,
    norm_install_dir: Option<&str>,
    opts: &ProcessWaitOptions<'_>,
    visited: &mut HashSet<u32>,
) -> std::io::Result<()> {
    if !visited.insert(pid) {
        return Ok(());
    }

    let (handle, owns_handle) = match provided_handle {
        Some(h) if !h.is_invalid() => (h, false),
        _ => {
            let mut access = PROCESS_SYNCHRONIZE;
            if opts.force_terminate_on_cancel {
                access |= PROCESS_TERMINATE;
            }
            match unsafe { OpenProcess(access, false, pid) } {
                Ok(h) => (h, true),
                Err(_) => return Ok(()), // Child may have exited since the snapshot.
            }
        }
    };

    // Poll every 120ms so cancel / skip-wait responds immediately.
    let wait_result = loop {
        if opts.cancel.load(Ordering::Relaxed) {
            if opts.force_terminate_on_cancel {
                unsafe {
                    let _ = TerminateProcess(handle, 1);
                }
            }
            break Ok(());
        }
        if opts.skip_wait.load(Ordering::Relaxed) {
            break Ok(());
        }
        match unsafe { WaitForSingleObject(handle, 120) } {
            WAIT_OBJECT_0 => break Ok(()),
            WAIT_TIMEOUT => continue,
            _ => break Err(std::io::Error::last_os_error()),
        }
    };

    if owns_handle {
        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    wait_result?;
    if !opts.track_children
        || opts.cancel.load(Ordering::Relaxed)
        || opts.skip_wait.load(Ordering::Relaxed)
    {
        return Ok(());
    }

    // Small settle grace period for self-extracting child uninstallers to appear.
    std::thread::sleep(std::time::Duration::from_millis(250));

    let temp_norm = std::env::temp_dir();
    let temp_prefix = normalize_path_str(&temp_norm);

    for proc in enumerate_processes() {
        // Never wait on processes already running before uninstall began!
        if visited.contains(&proc.pid) || opts.baseline_pids.contains(&proc.pid) {
            continue;
        }

        let is_direct_child = proc.parent_pid == pid;
        // Only the initial pass may recover helpers that lost their launcher. Descendants
        // are followed by parent PID, without adopting unrelated new setup processes.
        let is_related_orphan = provided_handle.is_some()
            && !opts.baseline_pids.contains(&proc.parent_pid)
            && !opts.force_terminate_on_cancel
            && proc.image_path.as_deref().is_some_and(|img| {
                let img_norm = normalize_path_str(img);
                let in_install = norm_install_dir.is_some_and(|dir| {
                    !dir.is_empty() && img_norm.starts_with(&format!("{dir}\\"))
                });
                let new_temp_uninstaller = img_norm
                    .strip_prefix(&format!("{temp_prefix}\\"))
                    .is_some_and(|rel| {
                        ["unins", "setup", "au_", "is-"]
                            .iter()
                            .any(|s| rel.contains(s))
                    });
                in_install || new_temp_uninstaller
            });

        if is_direct_child || is_related_orphan {
            wait_recursive(proc.pid, None, norm_install_dir, opts, visited)?;
        }
    }
    Ok(())
}

fn enumerate_processes() -> Vec<RunningProcess> {
    let mut out = Vec::with_capacity(256);
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return out;
    };
    if snap.is_invalid() {
        return out;
    }

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let pid = entry.th32ProcessID;
            let parent_pid = entry.th32ParentProcessID;
            let image_path = query_process_image(pid);
            out.push(RunningProcess {
                pid,
                parent_pid,
                image_path,
            });
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    unsafe {
        let _ = CloseHandle(snap);
    }
    out
}

fn query_process_image(pid: u32) -> Option<PathBuf> {
    if pid <= 4 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 520];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok && len > 0 {
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..len as usize],
        )))
    } else {
        None
    }
}
