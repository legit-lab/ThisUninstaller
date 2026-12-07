use crate::inventory::location::{
    is_generic_or_protected_dir, normalize_app_token, normalize_path_str, similarity,
};
use crate::inventory::shortcut::{collect_shortcut_paths, resolve_shortcut};
use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::exclusions::{is_excluded_registry_subkey, is_shared_publisher_token};
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
};

/// Surgical 3-stage file + 3-stage registry scanner modeled on `CScannerNormal`
/// (`WizardScannerNormal.cpp`: `ScanFiles` `0x447170` & `ScanRegistry` `0x44777a`).
pub struct NormalScanner;

impl LeftoverScanner for NormalScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        // Browser PWAs (`--uninstall-app-id=`) share the host browser binary and profile.
        // Only check their own lingering Uninstall key and matching shortcuts so we never
        // touch the host browser or a separate native desktop installation of the same name.
        if app.is_browser_pwa() {
            ctx.report(ScanProgress::new(40, "Checking web app shortcuts..."));
            if !ctx.is_cancelled() {
                scan_shortcuts(app, ctx);
            }
            ctx.report(ScanProgress::new(80, "Checking web app uninstall registration..."));
            if !ctx.is_cancelled() {
                if let (Some(hive), Some(subkey)) =
                    (app.registry_hive, app.registry_key_path.as_deref())
                {
                    if registry_key_exists(hive, subkey) {
                        ctx.push_item(LeftoverItem {
                            id: 0,
                            kind: LeftoverKind::RegistryKey,
                            display_path: format!("{}\\{subkey}", hive.short_name()),
                            fs_path: None,
                            reg_hive: Some(hive),
                            reg_subkey: Some(subkey.to_string()),
                            reg_value_name: None,
                            task_name: None,
                            size_bytes: None,
                            reason: "Remaining browser web-app uninstall entry".into(),
                            risk: RiskLevel::Safe,
                            selected: true,
                            adjudication: None,
                        });
                    }
                }
            }
            return;
        }

        // --- Stage 1: InstallLocation ---
        ctx.report(ScanProgress::new(10, "Checking install directory..."));
        if ctx.is_cancelled() {
            return;
        }
        if let Some(loc) = &app.install_location {
            if loc.is_dir() && !is_generic_or_protected_dir(loc) {
                let sz = calculate_dir_size(loc, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: loc.display().to_string(),
                    fs_path: Some(loc.clone()),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    size_bytes: sz,
                    reason: "Remaining installation directory".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        // --- Stage 2: Start Menu & Desktop Shortcuts ---
        ctx.report(ScanProgress::new(28, "Scanning Start Menu and Desktop shortcuts..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_shortcuts(app, ctx);

        // --- Stage 3: AppData / LocalAppData / ProgramData ---
        ctx.report(ScanProgress::new(48, "Scanning AppData and ProgramData folders..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_app_data_folders(app, ctx);

        // --- Stage 4: Lingering Uninstall Registry Key ---
        ctx.report(ScanProgress::new(62, "Checking uninstall registry entry..."));
        if ctx.is_cancelled() {
            return;
        }
        if let (Some(hive), Some(subkey)) = (app.registry_hive, app.registry_key_path.as_deref()) {
            if registry_key_exists(hive, subkey) {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryKey,
                    display_path: format!("{}\\{subkey}", hive.short_name()),
                    fs_path: None,
                    reg_hive: Some(hive),
                    reg_subkey: Some(subkey.to_string()),
                    reg_value_name: None,
                    task_name: None,
                    size_bytes: None,
                    reason: "Remaining uninstall registration entry".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        // --- Stage 5 & 6: Surgical HKCU\Software & HKLM\SOFTWARE scan ---
        ctx.report(ScanProgress::new(76, "Scanning HKCU\\Software..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_software_hive(app, RegistryHive::Hkcu, ctx);

        ctx.report(ScanProgress::new(90, "Scanning HKLM\\SOFTWARE..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_software_hive(app, RegistryHive::Hklm, ctx);
    }
}

fn scan_shortcuts(app: &AppEntry, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    let loc_prefix = app
        .install_location
        .as_deref()
        .map(normalize_path_str)
        .filter(|s| s.len() > 6)
        .map(|s| format!("{s}\\"));

    // 1. Inspect every Start Menu / Desktop `.lnk` by real `IShellLinkW` target AND filename.
    for lnk in collect_shortcut_paths() {
        if ctx.is_cancelled() {
            return;
        }
        let target_matches = loc_prefix.as_deref().is_some_and(|prefix| {
            resolve_shortcut(&lnk)
                .and_then(|info| info.target_path)
                .is_some_and(|t| normalize_path_str(&t).starts_with(prefix))
        });

        let name_matches = app_tok.len() >= 4
            && lnk
                .file_stem()
                .and_then(|s| s.to_str())
                .map(normalize_app_token)
                .is_some_and(|t| t.len() >= 4 && similarity(&app_tok, &t) >= 0.88);

        if target_matches || name_matches {
            let size_bytes = std::fs::metadata(&lnk).ok().map(|m| m.len());
            let reason = if target_matches {
                "Shortcut pointing to removed installation folder".into()
            } else {
                "Start Menu / Desktop shortcut".into()
            };
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::Shortcut,
                display_path: lnk.display().to_string(),
                fs_path: Some(lnk),
                reg_hive: None,
                reg_subkey: None,
                reg_value_name: None,
                task_name: None,
                size_bytes,
                reason,
                risk: RiskLevel::Safe,
                selected: true,
                adjudication: None,
            });
        }
    }

    // 2. Also match dedicated Start Menu folders named after the application.
    if app_tok.len() < 4 {
        return;
    }
    let mut program_roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        program_roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(progdata) = std::env::var_os("ProgramData") {
        program_roots.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    for root in program_roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if ctx.is_cancelled() {
                return;
            }
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let folder_tok = normalize_app_token(name);
            if folder_tok.len() >= 4 && similarity(&app_tok, &folder_tok) >= 0.88 {
                let size_bytes = calculate_dir_size(&path, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: path.display().to_string(),
                    fs_path: Some(path),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    size_bytes,
                    reason: "Start Menu program folder".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }
    }
}

fn scan_app_data_folders(app: &AppEntry, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    if app_tok.len() < 4 {
        return;
    }
    let pub_tok = app
        .publisher
        .as_deref()
        .map(normalize_app_token)
        .filter(|s| s.len() >= 4);

    let mut data_roots = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA", "ProgramData"] {
        if let Some(v) = std::env::var_os(var) {
            data_roots.push(PathBuf::from(v));
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let locallow = PathBuf::from(profile).join("AppData").join("LocalLow");
        if locallow.is_dir() {
            data_roots.push(locallow);
        }
    }

    for root in data_roots {
        if ctx.is_cancelled() || !root.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if ctx.is_cancelled() {
                return;
            }
            let path = entry.path();
            if !path.is_dir() || is_generic_or_protected_dir(&path) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let folder_tok = normalize_app_token(name);
            if folder_tok.len() < 4 {
                continue;
            }

            let app_sim = similarity(&app_tok, &folder_tok);
            if app_sim >= 0.86 && !is_shared_publisher_token(&folder_tok) {
                let sz = calculate_dir_size(&path, ctx.cancel);
                let (risk, selected) = if app_sim >= 0.94 {
                    (RiskLevel::Safe, true)
                } else {
                    (RiskLevel::Uncertain, false)
                };
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: path.display().to_string(),
                    fs_path: Some(path),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    size_bytes: sz,
                    reason: format!("Application data folder (match {:.0}%)", app_sim * 100.0),
                    risk,
                    selected,
                    adjudication: None,
                });
                continue;
            }

            // Check `<DataRoot>\<Publisher>\<App>` without ever flagging `<DataRoot>\<Publisher>` itself.
            if let Some(pt) = &pub_tok {
                if similarity(pt, &folder_tok) >= 0.86 {
                    scan_publisher_subfolder(&path, &app_tok, ctx);
                }
            }
        }
    }
}

fn scan_publisher_subfolder(pub_dir: &Path, app_tok: &str, ctx: &mut ScanContext<'_>) {
    let Ok(entries) = std::fs::read_dir(pub_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if ctx.is_cancelled() {
            return;
        }
        let path = entry.path();
        if !path.is_dir() || is_generic_or_protected_dir(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let sub_tok = normalize_app_token(name);
        if sub_tok.len() < 4 {
            continue;
        }
        let sim = similarity(app_tok, &sub_tok);
        if sim >= 0.84 {
            let sz = calculate_dir_size(&path, ctx.cancel);
            let risk = if sim >= 0.92 {
                RiskLevel::Safe
            } else {
                RiskLevel::Uncertain
            };
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::Directory,
                display_path: path.display().to_string(),
                fs_path: Some(path),
                reg_hive: None,
                reg_subkey: None,
                reg_value_name: None,
                task_name: None,
                size_bytes: sz,
                reason: format!("Publisher subfolder data (match {:.0}%)", sim * 100.0),
                risk,
                selected: risk.default_selected(),
                adjudication: None,
            });
        }
    }
}

fn scan_software_hive(app: &AppEntry, hive: RegistryHive, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    if app_tok.len() < 4 {
        return;
    }
    let pub_tok = app
        .publisher
        .as_deref()
        .map(normalize_app_token)
        .filter(|s| s.len() >= 4);

    let roots: &[(windows::Win32::System::Registry::REG_SAM_FLAGS, &str)] = match hive {
        RegistryHive::Hklm => &[
            (KEY_READ | KEY_WOW64_64KEY, "SOFTWARE"),
            (KEY_READ | KEY_WOW64_32KEY, r"SOFTWARE\WOW6432Node"),
        ],
        RegistryHive::Hkcu => &[(KEY_READ, "Software")],
    };

    let mut seen = HashSet::new();
    let hkey_root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };

    for &(sam, prefix) in roots {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        for name in enum_subkeys(hkey_root, prefix, sam) {
            if ctx.is_cancelled() {
                return;
            }
            let full_subkey = format!("{prefix}\\{name}");
            if is_excluded_registry_subkey(&full_subkey) {
                continue;
            }
            let key_tok = normalize_app_token(&name);
            if key_tok.len() < 4 {
                continue;
            }

            let app_sim = similarity(&app_tok, &key_tok);
            if app_sim >= 0.88 && !is_shared_publisher_token(&key_tok) {
                if seen.insert(full_subkey.to_ascii_lowercase()) {
                    let risk = if app_sim >= 0.95 {
                        RiskLevel::Safe
                    } else {
                        RiskLevel::Uncertain
                    };
                    ctx.push_item(LeftoverItem {
                        id: 0,
                        kind: LeftoverKind::RegistryKey,
                        display_path: format!("{}\\{full_subkey}", hive.short_name()),
                        fs_path: None,
                        reg_hive: Some(hive),
                        reg_subkey: Some(full_subkey),
                        reg_value_name: None,
                        task_name: None,
                        size_bytes: None,
                        reason: format!("Software registry key (match {:.0}%)", app_sim * 100.0),
                        risk,
                        selected: risk.default_selected(),
                        adjudication: None,
                    });
                }
                continue;
            }

            // Look one level deeper under `<Publisher>\<App>`.
            if let Some(pt) = &pub_tok {
                if similarity(pt, &key_tok) >= 0.86 {
                    for sub_name in enum_subkeys(hkey_root, &full_subkey, sam) {
                        let nested = format!("{full_subkey}\\{sub_name}");
                        if is_excluded_registry_subkey(&nested) {
                            continue;
                        }
                        let sub_tok = normalize_app_token(&sub_name);
                        let sub_sim = similarity(&app_tok, &sub_tok);
                        if sub_sim >= 0.86 && seen.insert(nested.to_ascii_lowercase()) {
                            let risk = if sub_sim >= 0.94 {
                                RiskLevel::Safe
                            } else {
                                RiskLevel::Uncertain
                            };
                            ctx.push_item(LeftoverItem {
                                id: 0,
                                kind: LeftoverKind::RegistryKey,
                                display_path: format!("{}\\{nested}", hive.short_name()),
                                fs_path: None,
                                reg_hive: Some(hive),
                                reg_subkey: Some(nested),
                                reg_value_name: None,
                                task_name: None,
                                size_bytes: None,
                                reason: format!(
                                    "Publisher software subkey (match {:.0}%)",
                                    sub_sim * 100.0
                                ),
                                risk,
                                selected: risk.default_selected(),
                                adjudication: None,
                            });
                        }
                    }
                }
            }
        }
    }
}

pub fn enum_subkeys(
    root: HKEY,
    subkey: &str,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Vec<String> {
    let mut out = Vec::new();
    let subkey_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), 0, sam, &mut hkey) }.is_err() {
        return out;
    }

    let mut idx = 0u32;
    let mut buf = vec![0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        idx += 1;
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_ok() {
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    out
}

pub fn registry_key_exists(hive: RegistryHive, subkey: &str) -> bool {
    let root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };
    let w = to_wide(subkey);
    let mut hkey = HKEY::default();
    let ok = unsafe {
        RegOpenKeyExW(root, PCWSTR(w.as_ptr()), 0, KEY_READ | KEY_WOW64_64KEY, &mut hkey)
    }
    .is_ok();
    if ok {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }
    ok
}
