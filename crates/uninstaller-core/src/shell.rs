use crate::error::{CoreError, CoreResult};
use crate::model::{format_bytes, AppEntry, RegistryHive};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Encodes a Rust `&OsStr` as a null-terminated UTF-16 vector for Win32 APIs.
pub fn to_wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// RAII single-instance mutex guard (`Local\ThisUninstallerMutex`).
pub struct SingleInstanceGuard {
    handle: HANDLE,
    already_running: bool,
}

impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> CoreResult<Self> {
        let wide = to_wide(name);
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }?;
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        Ok(Self {
            handle,
            already_running,
        })
    }

    pub fn is_already_running(&self) -> bool {
        self.already_running
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Checks whether the current process has Administrator privileges.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Relaunches the current executable with UAC elevation (`runas`).
pub fn relaunch_elevated() -> CoreResult<()> {
    let exe = std::env::current_exe()?;
    let verb = to_wide("runas");
    let file = to_wide(&exe);
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(CoreError::ProcessLaunch {
            command: exe.display().to_string(),
            reason: format!("ShellExecuteW(runas) returned {}", res.0 as isize),
        });
    }
    Ok(())
}

/// Opens Windows Registry Editor directly at the given hive + subkey via `LastKey`.
pub fn jump_to_registry(hive: RegistryHive, subkey: &str) -> CoreResult<()> {
    let applets_key = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit");
    let value_name = to_wide("LastKey");
    let full_key = format!("Computer\\{}\\{}", hive.as_str(), subkey);
    let full_wide = to_wide(&full_key);

    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(applets_key.as_ptr()),
            0,
            PWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if status.is_err() {
            return Err(CoreError::Registry {
                path: full_key,
                message: format!("RegCreateKeyExW failed: {:?}", status),
            });
        }
        let byte_slice = std::slice::from_raw_parts(
            full_wide.as_ptr().cast::<u8>(),
            full_wide.len() * std::mem::size_of::<u16>(),
        );
        let set_res = RegSetValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            0,
            REG_SZ,
            Some(byte_slice),
        );
        let _ = RegCloseKey(hkey);
        if set_res.is_err() {
            return Err(CoreError::Registry {
                path: full_key,
                message: format!("RegSetValueExW(LastKey) failed: {:?}", set_res),
            });
        }
    }

    let verb = to_wide("open");
    let exe = to_wide("regedit.exe");
    let params = to_wide("-m");
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(CoreError::ProcessLaunch {
            command: "regedit.exe".into(),
            reason: format!("ShellExecuteW returned {}", res.0 as isize),
        });
    }
    Ok(())
}

/// Opens a directory in Windows Explorer.
pub fn open_in_explorer(path: &Path) -> CoreResult<()> {
    let verb = to_wide("open");
    let exe = to_wide("explorer.exe");
    let arg = if path.is_file() {
        format!("/select,\"{}\"", path.display())
    } else {
        format!("\"{}\"", path.display())
    };
    let arg_w = to_wide(&arg);
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(arg_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(CoreError::ProcessLaunch {
            command: format!("explorer.exe {arg}"),
            reason: format!("ShellExecuteW returned {}", res.0 as isize),
        });
    }
    Ok(())
}

pub fn open_uninstall_source(app: &AppEntry) -> CoreResult<()> {
    use windows::Win32::System::ApplicationInstallationAndServicing::{
        INSTALLPROPERTY_INSTALLSOURCE, INSTALLPROPERTY_LOCALPACKAGE,
    };

    let msi_source = app.msi_product_code.as_deref().and_then(|guid| {
        [INSTALLPROPERTY_INSTALLSOURCE, INSTALLPROPERTY_LOCALPACKAGE]
            .into_iter()
            .filter_map(|property| crate::inventory::registry::msi_product_property(guid, property))
            .map(std::path::PathBuf::from)
            .find(|path| path.exists())
    });
    let path = msi_source.or_else(|| {
        [
            app.uninstall_string.as_deref(),
            app.quiet_uninstall_string.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(crate::inventory::location::extract_executable_path)
        .find(|path| path.is_absolute() && path.is_file())
    });
    let path = path.ok_or_else(|| CoreError::MissingUninstallCommand(app.display_name.clone()))?;
    open_in_explorer(&path)
}

/// Opens a URL in the user's default browser.
pub fn open_url(url: &str) -> CoreResult<()> {
    let verb = to_wide("open");
    let target = to_wide(url);
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err(CoreError::ProcessLaunch {
            command: url.to_string(),
            reason: format!("ShellExecuteW returned {}", res.0 as isize),
        });
    }
    Ok(())
}

/// Exports the current application inventory to a clean, self-contained HTML report.
pub fn export_html(apps: &[AppEntry], destination: &Path) -> CoreResult<()> {
    let mut file = File::create(destination)?;
    let total_bytes: u64 = apps.iter().filter_map(|a| a.size_bytes).sum();

    writeln!(
        file,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Installed Programs Report</title>\
         <style>body{{font-family:Segoe UI,system-ui,sans-serif;margin:24px;color:#111;background:#fafafa;}}\
         h1{{font-size:18px;margin:0 0 4px;}}p{{color:#555;font-size:13px;margin:0 0 16px;}}\
         table{{border-collapse:collapse;width:100%;font-size:13px;background:#fff;border:1px solid #e2e5ea;}}\
         th,td{{text-align:left;padding:6px 10px;border-bottom:1px solid #eef0f3;}}\
         th{{background:#f3f5f8;font-weight:600;}}tr:hover td{{background:#f8fafc;}}\
         .num{{text-align:right;font-variant-numeric:tabular-nums;}}</style></head><body>\
         <h1>Installed Programs ({})</h1>\
         <p>Total estimated size: {}</p>\
         <table><thead><tr><th>Name</th><th>Publisher</th><th>Version</th><th>Type</th><th class=\"num\">Size</th><th>Installed</th></tr></thead><tbody>",
        apps.len(),
        format_bytes(total_bytes)
    )?;

    for app in apps {
        writeln!(
            file,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td><td>{}</td></tr>",
            escape_html(&app.display_name),
            escape_html(app.publisher.as_deref().unwrap_or("")),
            escape_html(app.version.as_deref().unwrap_or("")),
            app.source.label(),
            app.size_bytes.map(format_bytes).unwrap_or_default(),
            escape_html(app.install_date.as_deref().unwrap_or("")),
        )?;
    }

    writeln!(file, "</tbody></table></body></html>")?;
    Ok(())
}

/// Opens a native Windows File Open dialog (`IFileOpenDialog`) filtered to `.exe` / `.msi`
/// installers for the Install Monitor.
pub fn pick_installer_file() -> Option<std::path::PathBuf> {
    pick_path(
        "Select Installer to Monitor",
        Some(("Installers (*.exe; *.msi)", "*.exe;*.msi")),
        false,
    )
}

pub fn pick_target_file(title: &str) -> Option<std::path::PathBuf> {
    pick_path(title, Some(("*.exe, *.lnk", "*.exe;*.lnk")), true)
}

pub fn pick_target_folder(title: &str) -> Option<std::path::PathBuf> {
    pick_path(title, None, true)
}

fn pick_path(
    title: &str,
    filter: Option<(&str, &str)>,
    preserve_links: bool,
) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut options = dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM;
            if preserve_links {
                options |= FOS_NODEREFERENCELINKS;
            }
            if let Some((name, spec)) = filter {
                options |= FOS_FILEMUSTEXIST;
                let name_w = to_wide(name);
                let spec_w = to_wide(spec);
                dialog
                    .SetFileTypes(&[COMDLG_FILTERSPEC {
                        pszName: PCWSTR(name_w.as_ptr()),
                        pszSpec: PCWSTR(spec_w.as_ptr()),
                    }])
                    .ok()?;
            } else {
                options |= FOS_PICKFOLDERS;
            }
            dialog.SetOptions(options).ok()?;
            let title_w = to_wide(title);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok().map(std::path::PathBuf::from);
            CoTaskMemFree(Some(pwstr.0.cast()));
            path
        })();
        if com_init {
            CoUninitialize();
        }
        result
    }
}

pub fn pick_html_report_file(name: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileSaveDialog, IFileSaveDialog, SIGDN_FILESYSPATH};

    unsafe {
        let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let name = to_wide(name);
            let filters = [COMDLG_FILTERSPEC {
                pszName: windows::core::w!("HTML files"),
                pszSpec: windows::core::w!("*.html"),
            }];
            dialog.SetFileTypes(&filters).ok()?;
            dialog.SetDefaultExtension(windows::core::w!("html")).ok()?;
            dialog.SetFileName(PCWSTR(name.as_ptr())).ok()?;
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let value = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = value.to_string().ok().map(std::path::PathBuf::from);
            CoTaskMemFree(Some(value.0.cast()));
            path
        })();
        if com_init {
            CoUninitialize();
        }
        result
    }
}

pub fn export_leftovers_html(
    name: &str,
    items: &[crate::model::LeftoverItem],
    destination: &Path,
) -> CoreResult<()> {
    let mut file = File::create(destination)?;
    writeln!(file, "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
        <title>Leftover scan</title><style>body{{font:16px system-ui;margin:2em}}\
        table{{border-collapse:collapse}}th,td{{text-align:left;padding:.4em;border:1px solid #bbb}}</style>\
        <h1>{}</h1><p>{} leftovers</p><table><thead><tr><th>Path</th><th>Type</th>\
        <th>Risk</th><th>Reason</th><th>Selected</th></tr></thead><tbody>", escape_html(name), items.len())?;
    for item in items {
        writeln!(
            file,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape_html(&item.display_path),
            item.kind.label(),
            item.risk.label(),
            escape_html(&item.reason),
            if item.selected { "Yes" } else { "No" }
        )?;
    }
    writeln!(file, "</tbody></table></html>")?;
    Ok(())
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}
