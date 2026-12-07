use crate::shell::to_wide;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

/// Metadata extracted from a Windows `.lnk` shortcut via native `IShellLinkW`.
#[derive(Debug, Clone)]
pub struct ShortcutInfo {
    pub lnk_path: PathBuf,
    pub target_path: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub icon_index: i32,
}

/// Resolves the target executable and icon location stored inside a `.lnk` file
/// using native Win32 COM (`IShellLinkW` + `IPersistFile`).
pub fn resolve_shortcut(lnk_path: &Path) -> Option<ShortcutInfo> {
    if !lnk_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    {
        return None;
    }

    unsafe {
        let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let path_w = to_wide(lnk_path);
            persist.Load(PCWSTR(path_w.as_ptr()), STGM_READ).ok()?;

            let mut target_buf = vec![0u16; 520];
            let target_path = if link
                .GetPath(&mut target_buf, std::ptr::null_mut(), 0)
                .is_ok()
            {
                let len = target_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(target_buf.len());
                let s = String::from_utf16_lossy(&target_buf[..len]);
                (!s.trim().is_empty()).then(|| PathBuf::from(s))
            } else {
                None
            };

            let mut icon_buf = vec![0u16; 520];
            let mut icon_idx = 0i32;
            let icon_path = if link
                .GetIconLocation(&mut icon_buf, &mut icon_idx)
                .is_ok()
            {
                let len = icon_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(icon_buf.len());
                let s = String::from_utf16_lossy(&icon_buf[..len]);
                (!s.trim().is_empty()).then(|| PathBuf::from(s))
            } else {
                None
            };

            Some(ShortcutInfo {
                lnk_path: lnk_path.to_path_buf(),
                target_path,
                icon_path,
                icon_index: icon_idx,
            })
        })();

        if com_init {
            CoUninitialize();
        }
        result
    }
}

/// Collects all `.lnk` files recursively (bounded to depth 3) under Start Menu and Desktop.
pub fn collect_shortcut_paths() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(progdata) = std::env::var_os("ProgramData") {
        roots.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        roots.push(PathBuf::from(profile).join("Desktop"));
    }
    if let Some(public) = std::env::var_os("PUBLIC") {
        roots.push(PathBuf::from(public).join("Desktop"));
    }

    let mut out = Vec::new();
    for root in roots {
        collect_lnks_recursive(&root, 0, &mut out);
    }
    out
}

fn collect_lnks_recursive(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnks_recursive(&path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}
