use crate::shell::to_wide;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetFolderPathW, ShellLink, CSIDL_COMMON_DESKTOPDIRECTORY, CSIDL_COMMON_PROGRAMS,
    CSIDL_COMMON_STARTMENU, CSIDL_COMMON_STARTUP, CSIDL_DESKTOPDIRECTORY, CSIDL_PROGRAMS,
    CSIDL_SENDTO, CSIDL_STARTMENU, CSIDL_STARTUP,
};

/// Metadata extracted from a Windows `.lnk` shortcut via native `IShellLinkW`.
#[derive(Debug, Clone)]
pub struct ShortcutInfo {
    pub lnk_path: PathBuf,
    pub target_path: Option<PathBuf>,
    pub arguments: Option<String>,
    pub icon_path: Option<PathBuf>,
    pub icon_index: i32,
}

/// Resolves the target executable, arguments, and icon location stored inside a `.lnk` file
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

            // A failed read must not turn a launcher into a direct app shortcut.
            let mut arg_buf = vec![0u16; 32768];
            link.GetArguments(&mut arg_buf).ok()?;
            let len = arg_buf.iter().position(|&c| c == 0)?;
            let args = String::from_utf16(&arg_buf[..len]).ok()?;
            let arguments = (!args.trim().is_empty()).then_some(args);

            let mut icon_buf = vec![0u16; 520];
            let mut icon_idx = 0i32;
            let icon_path = if link.GetIconLocation(&mut icon_buf, &mut icon_idx).is_ok() {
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
                arguments,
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

pub(crate) fn shell_folder(id: u32) -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    unsafe { SHGetFolderPathW(None, id as i32, None, 0, &mut buf) }.ok()?;
    let len = buf.iter().position(|&c| c == 0)?;
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Collects `.lnk` files recursively under the current and common Start menus.
pub fn collect_start_menu_shortcut_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in [CSIDL_PROGRAMS, CSIDL_COMMON_PROGRAMS]
        .into_iter()
        .filter_map(shell_folder)
    {
        collect_lnks_recursive(&root, 0, &mut out);
    }
    out
}

/// Includes Quick Launch and its pinned shortcuts, as well as Start Menu and Desktop.
pub fn collect_shortcut_paths() -> Vec<PathBuf> {
    let mut out = collect_start_menu_shortcut_paths();
    for root in [
        CSIDL_DESKTOPDIRECTORY,
        CSIDL_COMMON_DESKTOPDIRECTORY,
        CSIDL_SENDTO,
        CSIDL_STARTUP,
        CSIDL_COMMON_STARTUP,
        CSIDL_STARTMENU,
        CSIDL_COMMON_STARTMENU,
    ]
    .into_iter()
    .filter_map(shell_folder)
    {
        collect_lnks_recursive(&root, 0, &mut out);
    }
    for base in ["APPDATA", "ProgramData"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        collect_lnks_recursive(
            &PathBuf::from(base).join(r"Microsoft\Internet Explorer\Quick Launch"),
            0,
            &mut out,
        );
    }
    out.sort_unstable();
    out.dedup();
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
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_lnks_recursive(&path, depth + 1, out);
        } else if kind.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}
