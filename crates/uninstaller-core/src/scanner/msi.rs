use crate::inventory::location::{is_generic_or_protected_dir, normalize_path_str};
use crate::inventory::registry::msi_guid_to_compressed;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::{enum_subkeys, registry_key_exists};
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    KEY_WOW64_64KEY, REG_SZ,
};

const INSTALLER_USERDATA: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
const INSTALLER_FOLDERS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\Folders";

pub(super) fn is_installer_entry(key: &str, value: Option<&str>) -> bool {
    if key.eq_ignore_ascii_case(INSTALLER_FOLDERS) {
        return value.is_some_and(|v| {
            let path = std::path::Path::new(v);
            path.is_absolute()
                && !is_generic_or_protected_dir(path)
                && !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
        });
    }
    let Some((parent, leaf)) = key.rsplit_once('\\') else {
        return false;
    };
    let Some((user, kind)) = parent.rsplit_once('\\') else {
        return false;
    };
    let Some((root, sid)) = user.rsplit_once('\\') else {
        return false;
    };
    let code = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
    root.eq_ignore_ascii_case(INSTALLER_USERDATA)
        && !sid.is_empty()
        && code(leaf)
        && match value {
            Some(product) => kind.eq_ignore_ascii_case("Components") && code(product),
            None => kind.eq_ignore_ascii_case("Products"),
        }
}

/// Finds MSI product registrations, component references and folder records.
pub struct MsiScanner;

impl LeftoverScanner for MsiScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        ctx.report(ScanProgress::new(
            93,
            "Checking Windows Installer (MSI) traces...",
        ));
        if ctx.is_cancelled() {
            return;
        }

        let location = app
            .install_location
            .as_deref()
            .filter(|p| p.is_absolute() && !is_generic_or_protected_dir(p))
            .map(normalize_path_str);
        let product = app
            .msi_product_code
            .as_deref()
            .and_then(msi_guid_to_compressed);
        if product.is_some() || location.is_some() {
            for sid in enum_subkeys(
                HKEY_LOCAL_MACHINE,
                INSTALLER_USERDATA,
                KEY_READ | KEY_WOW64_64KEY,
            ) {
                if ctx.is_cancelled() {
                    return;
                }
                if let (Some(compressed), Some(guid)) = (&product, &app.msi_product_code) {
                    let prod_key = format!(r"{INSTALLER_USERDATA}\{sid}\Products\{compressed}");
                    if registry_key_exists(RegistryHive::Hklm, &prod_key) {
                        ctx.push_item(LeftoverItem {
                            id: 0,
                            kind: LeftoverKind::RegistryKey,
                            display_path: format!("HKLM\\{prod_key}"),
                            fs_path: None,
                            reg_hive: Some(RegistryHive::Hklm),
                            reg_subkey: Some(prod_key),
                            reg_value_name: None,
                            task_name: None,
                            env_path_entry: None,
                            size_bytes: None,
                            reason: format!("MSI product registration ({guid})"),
                            risk: RiskLevel::Safe,
                            selected: true,
                            adjudication: None,
                        });
                    }
                }
                // Components may outlive the product key after an interrupted uninstall.
                let path = format!(r"{INSTALLER_USERDATA}\{sid}\Components");
                scan_component_references(&path, product.as_deref(), location.as_deref(), ctx);
            }
        }

        // Check `Installer\Folders` values pointing inside the removed app's InstallLocation.
        if let Some(loc) = location {
            scan_installer_folders(&loc, ctx);
        }
    }
}

fn component_path_matches(value: &str, location: &str) -> bool {
    let mut value = value.replace('/', "\\").to_ascii_lowercase();
    if matches!(value.as_bytes(), [b'a'..=b'z', b'?', b'\\', ..]) {
        value.replace_range(1..2, ":");
    }
    !value.contains(r"\..\")
        && value
            .strip_prefix(location)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

fn scan_component_references(
    path: &str,
    product: Option<&str>,
    location: Option<&str>,
    ctx: &mut ScanContext<'_>,
) {
    let path_w = to_wide(path);
    let mut components = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path_w.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut components,
        )
    }
    .is_err()
    {
        return;
    }

    let mut index = 0;
    let mut value_name = [0u16; 256];
    let mut data = vec![0u16; 32768];
    while !ctx.is_cancelled() {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                components,
                index,
                PWSTR(name.as_mut_ptr()),
                &mut length,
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
        let mut component = HKEY::default();
        if unsafe {
            RegOpenKeyExW(
                components,
                PCWSTR(name.as_ptr()),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut component,
            )
        }
        .is_err()
        {
            continue;
        }
        let mut value_index = 0;
        while !ctx.is_cancelled() {
            let mut len = value_name.len() as u32;
            let mut bytes = (data.len() * 2) as u32;
            let mut kind = 0;
            let status = unsafe {
                RegEnumValueW(
                    component,
                    value_index,
                    PWSTR(value_name.as_mut_ptr()),
                    &mut len,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            value_index += 1;
            if status == windows::Win32::Foundation::ERROR_MORE_DATA {
                continue;
            }
            if status.is_err() {
                break;
            }
            if kind != REG_SZ.0 || !bytes.is_multiple_of(2) {
                continue;
            }
            let value = String::from_utf16_lossy(&value_name[..len as usize]);
            let owned = product.is_some_and(|p| value.eq_ignore_ascii_case(p));
            if !owned
                && !location.is_some_and(|loc| {
                    component_path_matches(
                        String::from_utf16_lossy(&data[..bytes as usize / 2])
                            .trim_end_matches('\0'),
                        loc,
                    )
                })
            {
                continue;
            }
            let component_name = String::from_utf16_lossy(&name[..length as usize]);
            let subkey = format!(r"{path}\{component_name}");
            // Only this product's value is eligible. Other products may use the same component.
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::RegistryValue,
                display_path: format!(r"HKLM\{subkey} -> {value}"),
                fs_path: None,
                reg_hive: Some(RegistryHive::Hklm),
                reg_subkey: Some(subkey),
                reg_value_name: Some(value),
                task_name: None,
                env_path_entry: None,
                size_bytes: None,
                reason: if owned {
                    "Windows Installer component reference for this product"
                } else {
                    "Windows Installer component path matches, but product ownership is unverified"
                }
                .into(),
                risk: if owned {
                    RiskLevel::Safe
                } else {
                    RiskLevel::SystemCritical
                },
                selected: owned,
                adjudication: None,
            });
        }
        unsafe {
            let _ = RegCloseKey(component);
        }
    }
    unsafe {
        let _ = RegCloseKey(components);
    }
}

fn scan_installer_folders(loc_norm: &str, ctx: &mut ScanContext<'_>) {
    let key_w = to_wide(INSTALLER_FOLDERS);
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
        if status == ERROR_NO_MORE_ITEMS
            || (status.is_err() && status != windows::Win32::Foundation::ERROR_MORE_DATA)
        {
            break;
        }
        if status.is_err() {
            continue;
        }

        let val_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let val_norm = val_name.trim_end_matches('\\').to_ascii_lowercase();
        if component_path_matches(&val_norm, loc_norm) {
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::RegistryValue,
                display_path: format!("HKLM\\{INSTALLER_FOLDERS} -> {val_name}"),
                fs_path: None,
                reg_hive: Some(RegistryHive::Hklm),
                reg_subkey: Some(INSTALLER_FOLDERS.to_string()),
                reg_value_name: Some(val_name),
                task_name: None,
                env_path_entry: None,
                size_bytes: None,
                reason: "MSI Installer\\Folders path trace".into(),
                // Folder names carry no product code and may be shared by several installers.
                risk: RiskLevel::Uncertain,
                selected: false,
                adjudication: None,
            });
        }
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_paths_match_drive_placeholder_and_directory_boundaries() {
        let root = r"c:\program files\tool";
        assert!(component_path_matches(
            r"C?\Program Files\Tool\tool.dll",
            root
        ));
        assert!(component_path_matches(
            r"C:\Program Files\Tool\tool.dll",
            root
        ));
        assert!(!component_path_matches(
            r"C?\Program Files\Toolbox\tool.dll",
            root
        ));
        assert!(!component_path_matches(
            r"C?\Program Files\Tool\..\shared.dll",
            root
        ));
    }
}
