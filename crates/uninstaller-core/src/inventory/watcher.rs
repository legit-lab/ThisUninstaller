use crate::shell::to_wide;
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_NOTIFY, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_NOTIFY_CHANGE_LAST_SET,
    REG_NOTIFY_CHANGE_NAME,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForMultipleObjects};

const UNINSTALL_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// Watches `HKLM` (64-bit & 32-bit) and `HKCU` Uninstall keys in real time via
/// `RegNotifyChangeKeyValue` and emits debounced reload signals when software is
/// installed or removed anywhere on the system.
pub fn spawn_registry_watcher(on_change: Sender<()>, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("registry-watcher".into())
        .spawn(move || {
            let roots = [
                (HKEY_LOCAL_MACHINE, KEY_NOTIFY | KEY_WOW64_64KEY),
                (HKEY_LOCAL_MACHINE, KEY_NOTIFY | KEY_WOW64_32KEY),
                (HKEY_CURRENT_USER, KEY_NOTIFY),
            ];
            let subkey_w = to_wide(UNINSTALL_SUBKEY);

            let mut keys: Vec<HKEY> = Vec::new();
            let mut events: Vec<HANDLE> = Vec::new();

            for &(root, sam) in &roots {
                let mut hkey = HKEY::default();
                if unsafe {
                    RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), 0, sam, &mut hkey)
                }
                .is_ok()
                {
                    if let Ok(evt) = unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
                        keys.push(hkey);
                        events.push(evt);
                    } else {
                        unsafe {
                            let _ = RegCloseKey(hkey);
                        }
                    }
                }
            }

            if keys.is_empty() {
                return;
            }

            let filter = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
            for (&hkey, &evt) in keys.iter().zip(events.iter()) {
                let _ = unsafe { RegNotifyChangeKeyValue(hkey, true, filter, evt, true) };
            }

            let mut last_emit = Instant::now()
                .checked_sub(Duration::from_secs(5))
                .unwrap_or_else(Instant::now);

            while !stop.load(Ordering::Relaxed) {
                let wait = unsafe { WaitForMultipleObjects(&events, false, 400) };
                let idx = wait.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if idx < events.len() {
                    let _ = unsafe { ResetEvent(events[idx]) };
                    let _ = unsafe {
                        RegNotifyChangeKeyValue(keys[idx], true, filter, events[idx], true)
                    };

                    // Debounce burst registry writes during multi-file installs/uninstalls.
                    if last_emit.elapsed() >= Duration::from_millis(650) {
                        last_emit = Instant::now();
                        std::thread::sleep(Duration::from_millis(350));
                        let _ = on_change.send(());
                    }
                }
            }

            for evt in events {
                unsafe {
                    let _ = CloseHandle(evt);
                }
            }
            for hkey in keys {
                unsafe {
                    let _ = RegCloseKey(hkey);
                }
            }
        })
        .ok();
}
