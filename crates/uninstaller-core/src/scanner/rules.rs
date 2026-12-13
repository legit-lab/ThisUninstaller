use crate::inventory::location::{
    is_generic_or_protected_dir, normalize_app_token, normalize_path_str,
};
use crate::inventory::registry::read_reg_string;
use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::enum_subkeys;
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use std::path::PathBuf;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, KEY_WOW64_64KEY,
};

/// Scans Windows startup entries (`CurrentVersion\Run` / `RunOnce`) and Windows
/// services (`SYSTEM\CurrentControlSet\Services`) that reference the removed app's
/// `InstallLocation`.
pub struct StartupAndServicesScanner;

impl LeftoverScanner for StartupAndServicesScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        let Some(loc) = app.install_location.as_deref() else {
            return;
        };
        let loc_norm = normalize_path_str(loc);
        if !loc.is_absolute() || loc_norm.len() <= 6 || is_generic_or_protected_dir(loc) {
            return;
        }
        let loc_prefix = format!("{loc_norm}\\");

        ctx.report(ScanProgress::new(
            92,
            "Checking startup entries and services...",
        ));
        if ctx.is_cancelled() {
            return;
        }

        for (hive, root) in [
            (RegistryHive::Hkcu, HKEY_CURRENT_USER),
            (RegistryHive::Hklm, HKEY_LOCAL_MACHINE),
        ] {
            for base in ["SOFTWARE", r"SOFTWARE\WOW6432Node"] {
                for leaf in ["Run", "RunOnce"] {
                    if ctx.is_cancelled() {
                        return;
                    }
                    let subkey = format!(r"{base}\Microsoft\Windows\CurrentVersion\{leaf}");
                    scan_run_key(
                        hive,
                        root,
                        &subkey,
                        KEY_READ | KEY_WOW64_64KEY,
                        &loc_prefix,
                        ctx,
                    );
                }
            }
        }

        // Check HKLM\SYSTEM\CurrentControlSet\Services for services pointing into InstallLocation.
        let services_root = r"SYSTEM\CurrentControlSet\Services";
        for svc_name in enum_subkeys(
            HKEY_LOCAL_MACHINE,
            services_root,
            KEY_READ | KEY_WOW64_64KEY,
        ) {
            if ctx.is_cancelled() {
                return;
            }
            let svc_key = format!(r"{services_root}\{svc_name}");
            let key_w = to_wide(&svc_key);
            let mut hkey = HKEY::default();
            if unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(key_w.as_ptr()),
                    0,
                    KEY_READ | KEY_WOW64_64KEY,
                    &mut hkey,
                )
            }
            .is_err()
            {
                continue;
            }
            let image_path = read_reg_string(hkey, "ImagePath");
            unsafe {
                let _ = RegCloseKey(hkey);
            }

            if let Some(img) = image_path {
                let img_norm = img.replace('/', "\\").to_ascii_lowercase();
                if img_norm.contains(&loc_prefix) {
                    ctx.push_item(LeftoverItem {
                        id: 0,
                        kind: LeftoverKind::RegistryKey,
                        display_path: format!("HKLM\\{svc_key}"),
                        fs_path: None,
                        reg_hive: Some(RegistryHive::Hklm),
                        reg_subkey: Some(svc_key),
                        reg_value_name: None,
                        task_name: None,
                        env_path_entry: None,
                        size_bytes: None,
                        reason: format!(
                            "Windows service referencing install directory ({svc_name})"
                        ),
                        risk: RiskLevel::Uncertain,
                        selected: false,
                        adjudication: None,
                    });
                }
            }
        }
        if !ctx.is_cancelled()
            && app.source == crate::model::AppSource::Portable
            && !is_generic_or_protected_dir(loc)
        {
            scan_environment_path(&loc_norm, ctx);
        }
    }
}

fn scan_environment_path(loc: &str, ctx: &mut ScanContext<'_>) {
    use crate::inventory::registry::expand_env_vars;
    let Some(raw) = super::user_path() else {
        return;
    };
    let bin = format!(r"{loc}\bin");
    let mut seen = std::collections::HashSet::new();
    for segment in super::path_segments(&raw)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let expanded = expand_env_vars(segment);
        let path = normalize_path_str(std::path::Path::new(&expanded));
        if (path == loc || path == bin) && seen.insert(super::normalize_path_segment(segment)) {
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::EnvironmentPath,
                display_path: format!(r"HKCU\Environment\Path → {segment}"),
                fs_path: None,
                reg_hive: Some(RegistryHive::Hkcu),
                reg_subkey: Some("Environment".into()),
                reg_value_name: Some("Path".into()),
                task_name: None,
                env_path_entry: Some(segment.to_owned()),
                size_bytes: None,
                reason: "Remove only this directory from the user PATH".into(),
                risk: RiskLevel::Uncertain,
                selected: false,
                adjudication: None,
            });
        }
    }
}

fn startup_executable_matches(command: &str, loc_prefix: &str) -> bool {
    let (exe, _) = crate::process::split_command_line(command);
    super::registry_traces::app_path_matches(&exe, loc_prefix.trim_end_matches('\\'))
}

#[test]
fn startup_path_in_arguments_is_not_proof_of_ownership() {
    let prefix = r"c:\apps\editor\";
    assert!(startup_executable_matches(
        r#""C:\Apps\Editor\main.exe" --silent"#,
        prefix
    ));
    assert!(!startup_executable_matches(
        r#"other.exe "C:\Apps\Editor\main.exe""#,
        prefix
    ));
    assert!(!startup_executable_matches(
        r"C:\Apps\Editor\..\other.exe",
        prefix
    ));
}

fn scan_run_key(
    hive: RegistryHive,
    root: HKEY,
    subkey: &str,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
    loc_prefix: &str,
    ctx: &mut ScanContext<'_>,
) {
    let key_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(key_w.as_ptr()), 0, sam, &mut hkey) }.is_err() {
        return;
    }

    let mut idx = 0u32;
    let mut name_buf = vec![0u16; 16384];
    loop {
        if ctx.is_cancelled() {
            break;
        }
        let mut name_len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        idx += 1;
        if status == ERROR_NO_MORE_ITEMS || status.is_err() {
            break;
        }
        let val_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if let Some(val_data) = read_reg_string(hkey, &val_name) {
            let data_norm = val_data.replace('/', "\\").to_ascii_lowercase();
            if data_norm.contains(loc_prefix) {
                let owned = startup_executable_matches(&val_data, loc_prefix);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryValue,
                    display_path: format!("{}\\{subkey} -> {val_name}", hive.short_name()),
                    fs_path: None,
                    reg_hive: Some(hive),
                    reg_subkey: Some(subkey.to_string()),
                    reg_value_name: Some(val_name),
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: None,
                    reason: "Startup autorun entry referencing install directory".into(),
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

    unsafe {
        let _ = RegCloseKey(hkey);
    }
}

struct CustomRule {
    app_tokens: &'static [&'static str],
    extra_dirs: &'static [(&'static str, &'static str, RiskLevel, &'static str)],
}

/// Application-specific cache and data paths that name matching can miss.
const CUSTOM_RULES: &[CustomRule] = &[
    CustomRule {
        app_tokens: &["visualstudiocode", "microsoftvisualstudiocode"],
        extra_dirs: &[
            (
                "APPDATA",
                "Code",
                RiskLevel::Uncertain,
                "VS Code user settings & cache",
            ),
            (
                "USERPROFILE",
                ".vscode",
                RiskLevel::Uncertain,
                "VS Code extensions directory",
            ),
        ],
    },
    CustomRule {
        app_tokens: &["discord"],
        extra_dirs: &[
            (
                "LOCALAPPDATA",
                "Discord",
                RiskLevel::Safe,
                "Discord application binaries & cache",
            ),
            (
                "APPDATA",
                "discord",
                RiskLevel::Safe,
                "Discord user cache & local storage",
            ),
            (
                "LOCALAPPDATA",
                "SquirrelTemp",
                RiskLevel::Uncertain,
                "Squirrel updater temp directory",
            ),
        ],
    },
    CustomRule {
        app_tokens: &["spotify"],
        extra_dirs: &[
            (
                "LOCALAPPDATA",
                "Spotify",
                RiskLevel::Safe,
                "Spotify offline cache",
            ),
            (
                "APPDATA",
                "Spotify",
                RiskLevel::Safe,
                "Spotify user configuration",
            ),
        ],
    },
    CustomRule {
        app_tokens: &["telegramdesktop", "telegram"],
        extra_dirs: &[(
            "APPDATA",
            "Telegram Desktop",
            RiskLevel::Uncertain,
            "Telegram Desktop session & media cache",
        )],
    },
    CustomRule {
        app_tokens: &["googlechrome"],
        extra_dirs: &[(
            "LOCALAPPDATA",
            r"Google\Chrome",
            RiskLevel::Uncertain,
            "Chrome user profiles & cache",
        )],
    },
    CustomRule {
        app_tokens: &["mozillafirefox"],
        extra_dirs: &[
            (
                "APPDATA",
                r"Mozilla\Firefox",
                RiskLevel::Uncertain,
                "Firefox user profiles",
            ),
            (
                "LOCALAPPDATA",
                r"Mozilla\Firefox",
                RiskLevel::Safe,
                "Firefox disk cache",
            ),
        ],
    },
    CustomRule {
        app_tokens: &["obsstudio"],
        extra_dirs: &[(
            "APPDATA",
            "obs-studio",
            RiskLevel::Uncertain,
            "OBS Studio scenes & configuration",
        )],
    },
    CustomRule {
        app_tokens: &["vlcmediaplayer"],
        extra_dirs: &[(
            "APPDATA",
            "vlc",
            RiskLevel::Safe,
            "VLC configuration & art cache",
        )],
    },
];

pub struct CustomRulesScanner;

impl LeftoverScanner for CustomRulesScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        let token = normalize_app_token(&app.display_name);
        if token.len() < 3 {
            return;
        }

        for rule in CUSTOM_RULES {
            if !rule.app_tokens.iter().any(|t| *t == token) {
                continue;
            }
            for &(env_var, rel_path, risk, reason) in rule.extra_dirs {
                if ctx.is_cancelled() {
                    return;
                }
                let Some(base) = std::env::var_os(env_var) else {
                    continue;
                };
                let full = PathBuf::from(base).join(rel_path);
                if full.is_dir() && !is_generic_or_protected_dir(&full) {
                    let sz = calculate_dir_size(&full, ctx.cancel);
                    ctx.push_item(LeftoverItem {
                        id: 0,
                        kind: LeftoverKind::Directory,
                        display_path: full.display().to_string(),
                        fs_path: Some(full),
                        reg_hive: None,
                        reg_subkey: None,
                        reg_value_name: None,
                        task_name: None,
                        env_path_entry: None,
                        size_bytes: sz,
                        reason: format!("Custom rule: {reason}"),
                        risk,
                        selected: risk.default_selected(),
                        adjudication: None,
                    });
                }
            }
        }
    }
}
