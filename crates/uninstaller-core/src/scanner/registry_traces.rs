use super::exclusions::{is_excluded_registry_subkey, is_shared_publisher_token};
use super::normal::enum_subkeys;
use super::tasks_shell::read_key_string;
use super::ScanContext;
use crate::inventory::location::{is_generic_or_protected_dir, normalize_path_str};
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::shell::to_wide;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_MORE_DATA;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_SZ,
};

const APP_PATHS: &str = r"Microsoft\Windows\CurrentVersion\App Paths";

struct TraceSearch<'a> {
    hive: RegistryHive,
    root: HKEY,
    name: &'a str,
    registration: Option<&'a str>,
    location: Option<String>,
}

pub(super) fn scan(app: &AppEntry, hive: RegistryHive, ctx: &mut ScanContext<'_>) {
    let search = TraceSearch {
        hive,
        root: match hive {
            RegistryHive::Hkcu => HKEY_CURRENT_USER,
            RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        },
        name: app.display_name.trim(),
        registration: app
            .registry_key_path
            .as_deref()
            .and_then(|p| p.rsplit('\\').next()),
        location: app
            .install_location
            .as_deref()
            .filter(|p| p.is_absolute() && !is_generic_or_protected_dir(p))
            .map(normalize_path_str),
    };
    // Use explicit paths in the same registry view used by backup and cleanup.
    for base in ["SOFTWARE", r"SOFTWARE\WOW6432Node"] {
        if ctx.is_cancelled() {
            return;
        }
        search.walk(base, ctx);
        if let Some(location) = &search.location {
            let parent = format!(r"{base}\{APP_PATHS}");
            for exe in enum_subkeys(search.root, &parent, KEY_READ | KEY_WOW64_64KEY) {
                if ctx.is_cancelled() {
                    return;
                }
                let key = format!(r"{parent}\{exe}");
                if exe.to_ascii_lowercase().ends_with(".exe")
                    && read_key_string(search.root, &key, "")
                        .is_some_and(|v| app_path_matches(&v, location))
                {
                    push_key(
                        ctx,
                        hive,
                        key,
                        "App Paths executable in the installation directory",
                        RiskLevel::Uncertain,
                    );
                }
            }
        }
    }
}

impl TraceSearch<'_> {
    fn walk(&self, base: &str, ctx: &mut ScanContext<'_>) {
        let mut pending = vec![base.to_owned()];
        let mut name = vec![0u16; 16384];
        let mut data = vec![0u16; 2048];
        while let Some(path) = pending.pop() {
            if ctx.is_cancelled() {
                return;
            }
            let wide = to_wide(&path);
            let mut key = HKEY::default();
            if unsafe {
                RegOpenKeyExW(
                    self.root,
                    PCWSTR(wide.as_ptr()),
                    0,
                    KEY_READ | KEY_WOW64_64KEY,
                    &mut key,
                )
            }
            .is_err()
            {
                continue;
            }
            let mut index = 0;
            while !ctx.is_cancelled() {
                let mut len = 256;
                let status = unsafe {
                    RegEnumKeyExW(
                        key,
                        index,
                        PWSTR(name.as_mut_ptr()),
                        &mut len,
                        None,
                        PWSTR::null(),
                        None,
                        None,
                    )
                };
                if status.is_err() {
                    break;
                }
                index += 1;
                let leaf = String::from_utf16_lossy(&name[..len as usize]);
                if leaf.eq_ignore_ascii_case("WOW6432Node") || leaf.contains(['\n', '\r']) {
                    continue;
                }
                let child = format!(r"{path}\{leaf}");
                if is_excluded_registry_subkey(&child) {
                    continue;
                }
                // A matching key covers its children. Never infer ownership of a parent from a value.
                if ctx
                    .seen_paths
                    .contains(&format!(r"{}\{child}", self.hive.short_name()).to_ascii_lowercase())
                {
                    continue;
                }
                if leaf.len() >= 4
                    && (leaf.eq_ignore_ascii_case(self.name)
                        || self
                            .registration
                            .is_some_and(|s| leaf.eq_ignore_ascii_case(s)))
                    && !is_shared_publisher_token(&leaf)
                {
                    push_key(
                        ctx,
                        self.hive,
                        child,
                        "Exact application or uninstall key name",
                        RiskLevel::Uncertain,
                    );
                } else {
                    pending.push(child);
                }
            }
            if path != base {
                if let Some(location) = &self.location {
                    let mut index = 0;
                    while !ctx.is_cancelled() {
                        let mut len = name.len() as u32;
                        let mut bytes = (data.len() * 2) as u32;
                        let mut kind = 0;
                        let status = unsafe {
                            RegEnumValueW(
                                key,
                                index,
                                PWSTR(name.as_mut_ptr()),
                                &mut len,
                                None,
                                Some(&mut kind),
                                Some(data.as_mut_ptr().cast()),
                                Some(&mut bytes),
                            )
                        };
                        if status == ERROR_MORE_DATA {
                            if kind == REG_SZ.0
                                && bytes <= 131072
                                && bytes as usize > data.len() * 2
                            {
                                data.resize((bytes as usize).div_ceil(2), 0);
                            } else {
                                index += 1;
                            }
                            continue;
                        }
                        if status.is_err() {
                            break;
                        }
                        index += 1;
                        if kind != REG_SZ.0 || bytes < 2 || !bytes.is_multiple_of(2) {
                            continue;
                        }
                        let Ok(text) = String::from_utf16(&data[..bytes as usize / 2]) else {
                            continue;
                        };
                        let text = text.trim_end_matches('\0');
                        if text.contains('\0') || !contains_install_path(text, location) {
                            continue;
                        }
                        let value = String::from_utf16_lossy(&name[..len as usize]);
                        if value.contains(['\n', '\r']) {
                            continue;
                        }
                        ctx.push_item(LeftoverItem {
                            id: 0,
                            kind: LeftoverKind::RegistryValue,
                            display_path: format!(r"{}\{path} -> {value}", self.hive.short_name()),
                            fs_path: None,
                            reg_hive: Some(self.hive),
                            reg_subkey: Some(path.clone()),
                            reg_value_name: Some(value),
                            task_name: None,
                            env_path_entry: None,
                            size_bytes: None,
                            reason: "Registry string references the installation directory".into(),
                            risk: RiskLevel::Uncertain,
                            selected: false,
                            adjudication: None,
                        });
                    }
                }
            }
            unsafe {
                let _ = RegCloseKey(key);
            }
        }
    }
}

pub(super) fn push_key(
    ctx: &mut ScanContext<'_>,
    hive: RegistryHive,
    key: String,
    reason: &str,
    risk: RiskLevel,
) {
    ctx.push_item(LeftoverItem {
        id: 0,
        kind: LeftoverKind::RegistryKey,
        display_path: format!(r"{}\{key}", hive.short_name()),
        fs_path: None,
        reg_hive: Some(hive),
        reg_subkey: Some(key),
        reg_value_name: None,
        task_name: None,
        env_path_entry: None,
        size_bytes: None,
        reason: reason.into(),
        risk,
        selected: risk.default_selected(),
        adjudication: None,
    });
}

pub(super) fn app_path_matches(value: &str, location: &str) -> bool {
    let path = normalize_path_str(Path::new(value));
    path.ends_with(".exe")
        && !path.contains('"')
        && !path.contains(r"\..\")
        && path
            .strip_prefix(location)
            .is_some_and(|tail| tail.starts_with('\\'))
}

pub(super) fn is_app_path_key(lower: &str) -> bool {
    [r"software\", r"software\wow6432node\"]
        .iter()
        .any(|prefix| {
            lower
                .strip_prefix(prefix)
                .and_then(|p| p.strip_prefix(r"microsoft\windows\currentversion\app paths\"))
                .is_some_and(|leaf| leaf.ends_with(".exe") && !leaf.contains('\\'))
        })
}

fn contains_install_path(text: &str, location: &str) -> bool {
    let text = text.replace('/', "\\").to_ascii_lowercase();
    text.match_indices(location).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = &text[i + location.len()..];
        before.is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ';' | ',' | '@'))
            && (after.is_empty() || after.starts_with(['\\', '"', '\'', ';', ',']))
            && !after.contains(r"\..\")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn app_paths_require_a_direct_registration_and_an_executable_inside_the_app() {
        let dir = r"c:\apps\editor";
        assert!(app_path_matches(r#""C:\Apps\Editor\bin\editor.exe""#, dir));
        assert!(!app_path_matches(r"C:\Apps\EditorNew\editor.exe", dir));
        assert!(!app_path_matches(r"C:\Apps\Editor\..\tool.exe", dir));
        assert!(is_app_path_key(
            r"software\wow6432node\microsoft\windows\currentversion\app paths\alias.exe"
        ));
        assert!(!is_app_path_key(
            r"software\microsoft\windows\currentversion\app paths"
        ));
        assert!(!is_app_path_key(
            r"software\microsoft\windows\currentversion\app paths\nested\app.exe"
        ));
    }

    #[test]
    fn deep_scan_and_cleanup_preserve_sibling_values_and_restore_the_exact_match() {
        use crate::scanner::{delete_registry_key, delete_selected_leftovers};
        use std::process::Command;
        let base = format!(r"Software\ThisUninstallerTraceTest-{}", std::process::id());
        let nested = format!(r"{base}\Vendor\Suite\Settings\Launch");
        let key = format!(r"HKCU\{nested}");
        let reg = |args: &[&str]| {
            Command::new("reg.exe")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(!super::super::normal::registry_key_exists(
            RegistryHive::Hkcu,
            &base
        ));
        for kind in ["REG_EXPAND_SZ", "REG_MULTI_SZ"] {
            assert!(reg(&[
                "add",
                &key,
                "/v",
                kind,
                "/t",
                kind,
                "/d",
                r"C:\Tools\Editor\bin\app.exe",
                "/f",
                "/reg:64"
            ]));
        }
        for (value, text) in [
            ("App", r"C:\Tools\Editor\bin\app.exe"),
            ("Other", r"C:\Tools\EditorNew\bin\app.exe"),
        ] {
            assert!(reg(&[
                "add", &key, "/v", value, "/d", text, "/f", "/reg:64"
            ]));
        }
        let mut ctx = ScanContext {
            cancel: &AtomicBool::new(false),
            items: Vec::new(),
            seen_paths: Default::default(),
            on_progress: &mut |_| {},
        };
        TraceSearch {
            hive: RegistryHive::Hkcu,
            root: HKEY_CURRENT_USER,
            name: "Editor",
            registration: None,
            location: Some(r"c:\tools\editor".into()),
        }
        .walk(&base, &mut ctx);
        assert_eq!(ctx.items.len(), 1);
        let item = &mut ctx.items[0];
        assert_eq!(item.reg_subkey.as_deref(), Some(nested.as_str()));
        assert_eq!(item.reg_value_name.as_deref(), Some("App"));
        assert!(!item.selected);
        item.selected = true;
        let report = delete_selected_leftovers(&ctx.items);
        let backup = report.backup_reg_path.unwrap();
        assert_eq!(report.removed_count, 1);
        assert!(read_key_string(HKEY_CURRENT_USER, &nested, "App").is_none());
        assert!(read_key_string(HKEY_CURRENT_USER, &nested, "Other").is_some());
        for kind in ["REG_EXPAND_SZ", "REG_MULTI_SZ"] {
            assert!(reg(&["query", &key, "/v", kind, "/reg:64"]));
        }
        crate::backup::restore_backup(&backup).unwrap();
        assert_eq!(
            read_key_string(HKEY_CURRENT_USER, &nested, "App").as_deref(),
            Some(r"C:\Tools\Editor\bin\app.exe")
        );
        std::fs::remove_file(backup).unwrap();
        delete_registry_key(RegistryHive::Hkcu, &base).unwrap();
    }
}
