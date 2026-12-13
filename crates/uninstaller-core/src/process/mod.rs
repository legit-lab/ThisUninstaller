pub mod tracker;

use crate::error::{CoreError, CoreResult};
use crate::inventory::uwp::remove_store_app;
use crate::model::{AppEntry, AppSource};
use crate::shell::to_wide;
use std::sync::atomic::AtomicBool;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Runs the native uninstaller for a Desktop or Store application and waits for its
/// newly spawned process tree to complete (ignoring pre-existing processes).
pub fn run_uninstaller(
    app: &AppEntry,
    quiet: bool,
    cancel: &AtomicBool,
    skip_wait: &AtomicBool,
) -> CoreResult<()> {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    if app.source == AppSource::StoreUwp {
        let full_name = app
            .package_full_name
            .as_deref()
            .ok_or_else(|| CoreError::MissingUninstallCommand(app.display_name.clone()))?;
        return remove_store_app(full_name);
    }

    let mut commands = [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ];
    if quiet {
        commands.reverse();
    }
    let raw_cmd = commands
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .ok_or_else(|| CoreError::MissingUninstallCommand(app.display_name.clone()))?;

    let normalized_cmd = normalize_msi_command(raw_cmd);
    let is_pwa = app.is_browser_pwa();
    // For browser PWAs (`--uninstall-app-id=`), do not track host browser child processes.
    let track_children = !is_pwa;
    let install_loc = if is_pwa {
        None
    } else {
        app.install_location.as_deref()
    };
    launch_and_wait(
        &normalized_cmd,
        install_loc,
        track_children,
        cancel,
        skip_wait,
    )
}

/// Launches the application's Modify / Repair command (`ModifyPath`) if defined.
pub fn run_modifier(app: &AppEntry, cancel: &AtomicBool) -> CoreResult<()> {
    let raw = app
        .modify_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::MissingUninstallCommand(app.display_name.clone()))?;
    let no_skip = AtomicBool::new(false);
    launch_and_wait(raw, app.install_location.as_deref(), true, cancel, &no_skip)
}

/// Converts `msiexec /I{GUID}` (Modify) into `msiexec /X{GUID}` (Uninstall).
pub fn normalize_msi_command(cmd: &str) -> String {
    if !is_msi_command(cmd) {
        return cmd.to_string();
    }
    let (_, args) = split_command_line(cmd);
    let mut rest = args.as_str();
    // Skip only known, argument-free UI switches. A quoted property or log path can contain /I.
    while let Some((word, tail)) = rest.split_once(char::is_whitespace) {
        if !matches!(
            word.to_ascii_lowercase().as_str(),
            "/quiet"
                | "/passive"
                | "/qn"
                | "/qb"
                | "/norestart"
                | "/promptrestart"
                | "/forcerestart"
        ) {
            break;
        }
        rest = tail.trim_start();
    }
    if let [b'/' | b'-', b'i' | b'I', b'{' | b'"' | b' ' | b'\t', ..] = rest.as_bytes() {
        let pos = cmd.trim_end().len() - rest.len();
        let mut out = cmd.to_owned();
        out.replace_range(pos..pos + 2, "/X");
        return out;
    }
    cmd.to_string()
}

fn launch_and_wait(
    command_line: &str,
    install_location: Option<&std::path::Path>,
    track_children: bool,
    cancel: &AtomicBool,
    skip_wait: &AtomicBool,
) -> CoreResult<()> {
    // Capture ALL running PIDs BEFORE launching so pre-existing processes are never awaited.
    let baseline_pids = tracker::snapshot_all_pids();
    let wait_opts = tracker::ProcessWaitOptions {
        install_location,
        baseline_pids: &baseline_pids,
        track_children,
        cancel,
        skip_wait,
        force_terminate_on_cancel: false,
    };

    let mut cmd_w = to_wide(command_line);
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            PWSTR(cmd_w.as_mut_ptr()),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    };

    if created.is_ok() {
        unsafe {
            let _ = CloseHandle(pi.hThread);
        }
        return wait_for_uninstaller(command_line, pi.dwProcessId, pi.hProcess, &wait_opts);
    }

    // Fallback to ShellExecuteExW (handles UAC-required installers, .msi, .lnk, or shell verbs).
    let (file, args) = split_command_line(command_line);
    let file_w = to_wide(&file);
    let args_w = to_wide(&args);
    let verb_w = to_wide("open");

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: if args.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(args_w.as_ptr())
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    if unsafe { ShellExecuteExW(&mut sei) }.is_err() {
        return Err(CoreError::ProcessLaunch {
            command: command_line.to_string(),
            reason: "Both CreateProcessW and ShellExecuteExW failed".into(),
        });
    }

    let process = sei.hProcess;
    if !process.is_invalid() {
        let pid = unsafe { windows::Win32::System::Threading::GetProcessId(process) };
        return wait_for_uninstaller(command_line, pid, process, &wait_opts);
    }

    Err(CoreError::ProcessLaunch {
        command: command_line.to_string(),
        reason: "Windows returned no process handle to verify completion".into(),
    })
}

fn wait_for_uninstaller(
    command: &str,
    pid: u32,
    handle: windows::Win32::Foundation::HANDLE,
    options: &tracker::ProcessWaitOptions<'_>,
) -> CoreResult<()> {
    use std::sync::atomic::Ordering;
    use windows::Win32::System::Threading::GetExitCodeProcess;

    let waited = tracker::wait_for_process_and_children(pid, Some(handle), options);
    let mut code = 0;
    let result = unsafe { GetExitCodeProcess(handle, &mut code) };
    unsafe {
        let _ = CloseHandle(handle);
    }

    if options.cancel.load(Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    waited?;
    result?;
    if options.skip_wait.load(Ordering::Relaxed) && code == 259 {
        return Ok(());
    }
    // Windows Installer can finish successfully while requesting a restart.
    if code == 0 || (matches!(code, 1641 | 3010) && is_msi_command(command)) {
        return Ok(());
    }
    Err(CoreError::ProcessExit {
        command: command.into(),
        code,
    })
}

fn is_msi_command(command: &str) -> bool {
    let (exe, _) = split_command_line(command);
    std::path::Path::new(&exe)
        .file_name()
        .and_then(|stem| stem.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("msiexec") || name.eq_ignore_ascii_case("msiexec.exe")
        })
}

/// Splits a command line into `(executable, arguments)` preserving quoted paths.
pub fn split_command_line(cmd: &str) -> (String, String) {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some((exe, args)) = trimmed.split_once(char::is_whitespace) {
        if exe.eq_ignore_ascii_case("msiexec") {
            return (exe.to_owned(), args.trim().to_owned());
        }
    }
    for ext in [".exe", ".msi", ".bat", ".cmd"] {
        if let Some((pos, _)) = lower.match_indices(ext).find(|(pos, _)| {
            let tail = &lower[pos + ext.len()..];
            tail.is_empty() || tail.starts_with(char::is_whitespace)
        }) {
            let split_at = pos + ext.len();
            return (
                trimmed[..split_at].trim().to_string(),
                trimmed[split_at..].trim().to_string(),
            );
        }
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((exe, args)) => (exe.to_string(), args.trim().to_string()),
        None => (trimmed.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_real_process_and_reports_failed_exit_code() {
        let cmd = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let cancel = AtomicBool::new(false);
        let skip = AtomicBool::new(false);
        let command = format!(r#""{cmd}" /D /C exit 37"#);
        assert!(matches!(
            launch_and_wait(&command, None, false, &cancel, &skip),
            Err(CoreError::ProcessExit { code: 37, .. })
        ));
        let command = format!(r#""{cmd}" /D /C exit 0"#);
        assert!(launch_and_wait(&command, None, false, &cancel, &skip).is_ok());
    }

    #[test]
    fn cancellation_prevents_launch_and_wait_skip_does_not_hide_a_completed_failure() {
        let cancel = AtomicBool::new(true);
        let skip = AtomicBool::new(false);
        assert!(matches!(
            launch_and_wait("never-launched.exe", None, false, &cancel, &skip),
            Err(CoreError::Cancelled)
        ));
        let cmd = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let mut child = std::process::Command::new(cmd)
            .args(["/D", "/C", "exit 1602"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        use std::os::windows::io::IntoRawHandle;
        let handle = windows::Win32::Foundation::HANDLE(child.into_raw_handle());
        let options = tracker::ProcessWaitOptions {
            install_location: None,
            baseline_pids: &Default::default(),
            track_children: false,
            cancel: &skip,
            skip_wait: &cancel,
            force_terminate_on_cancel: false,
        };
        assert!(matches!(
            wait_for_uninstaller("fixture", pid, handle, &options),
            Err(CoreError::ProcessExit { code: 1602, .. })
        ));
    }

    #[test]
    fn rewrites_msi_modify_to_uninstall() {
        assert_eq!(
            normalize_msi_command(r#"msiexec /qn /I "C:\My App.msi" /norestart"#),
            r#"msiexec /qn /X "C:\My App.msi" /norestart"#
        );
        for cmd in [
            r#"msiexec /x {code} LOG="/I {other}""#,
            "msiexec.cmd /I{code}",
            "msiexec /install",
        ] {
            assert_eq!(normalize_msi_command(cmd), cmd);
        }
        assert_eq!(
            normalize_msi_command("MsiExec.exe /I{11111111-2222-3333-4444-555555555555}"),
            "MsiExec.exe /X{11111111-2222-3333-4444-555555555555}"
        );
        assert_eq!(
            normalize_msi_command(r#""C:\Program Files\Foo\uninstall.exe" /S"#),
            r#""C:\Program Files\Foo\uninstall.exe" /S"#
        );
        assert_eq!(
            normalize_msi_command(r#"msiexec.exe /x {code} LOG="/input""#),
            r#"msiexec.exe /x {code} LOG="/input""#
        );
    }

    #[test]
    fn splits_quoted_and_unquoted_command_lines() {
        let (exe, args) = split_command_line(r#""C:\Program Files\My App\unins000.exe" /SILENT"#);
        assert_eq!(exe, r"C:\Program Files\My App\unins000.exe");
        assert_eq!(args, "/SILENT");

        let (exe2, args2) = split_command_line(r"C:\Program Files\My App\unins000.exe /VERYSILENT");
        assert_eq!(exe2, r"C:\Program Files\My App\unins000.exe");
        assert_eq!(args2, "/VERYSILENT");
    }
}
