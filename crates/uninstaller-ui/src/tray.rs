use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW, NIF_ICON,
    NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, LoadIconW, RegisterWindowMessageW, SetForegroundWindow,
    ShowWindow, SW_RESTORE, SW_SHOW, WM_APP, WM_LBUTTONUP, WM_NCDESTROY,
};

const ICON_ID: u32 = 1;
const ICON_MESSAGE: u32 = WM_APP + 67;

pub struct TrayIcon(HWND);

impl TrayIcon {
    pub fn register() -> Option<Self> {
        unsafe {
            let window = FindWindowW(None, w!("ThisUninstaller")).ok()?;
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner != std::process::id() {
                return None;
            }
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if !SetWindowSubclass(window, Some(window_proc), ICON_ID as usize, taskbar_created as usize).as_bool() {
                return None;
            }
            if !add_icon(window) {
                let _ = RemoveWindowSubclass(window, Some(window_proc), ICON_ID as usize);
                return None;
            }
            Some(Self(window))
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(self.0));
            let _ = RemoveWindowSubclass(self.0, Some(window_proc), ICON_ID as usize);
        }
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn add_icon(window: HWND) -> bool {
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else { return false; };
    // Windows encodes integer resource identifiers as pointer-sized values.
    let resource = PCWSTR(std::ptr::without_provenance(1));
    let Ok(icon) = (unsafe { LoadIconW(module, resource) }) else { return false; };
    let mut data = icon_data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = ICON_MESSAGE;
    data.hIcon = icon;
    let mut tooltip = [0u16; 128];
    for (unit, character) in tooltip.iter_mut().zip("ThisUninstaller".encode_utf16()) {
        *unit = character;
    }
    data.szTip = tooltip;
    unsafe { Shell_NotifyIconW(NIM_ADD, &data).as_bool() }
}

unsafe extern "system" fn window_proc(
    window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, taskbar_created: usize,
) -> LRESULT {
    if message == ICON_MESSAGE && lparam.0 as u32 == WM_LBUTTONUP {
        let _ = ShowWindow(window, SW_RESTORE);
        let _ = SetForegroundWindow(window);
        return LRESULT(0);
    }
    if taskbar_created != 0 && message as usize == taskbar_created && !add_icon(window) {
        let _ = ShowWindow(window, SW_SHOW);
    }
    if message == WM_NCDESTROY {
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
        let _ = RemoveWindowSubclass(window, Some(window_proc), id);
    }
    DefSubclassProc(window, message, wparam, lparam)
}
