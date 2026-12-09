use crate::inventory::location::normalize_path_str;
use crate::inventory::registry::msi_guid_to_compressed;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::{enum_subkeys, registry_key_exists};
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY,
};

const INSTALLER_USERDATA: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
const INSTALLER_FOLDERS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\Folders";

/// MSI trace scanner modeled on `CScannerMSI::ScanMSITraces`.
pub struct MsiScanner;

impl LeftoverScanner for MsiScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        ctx.report(ScanProgress::new(93, "Checking Windows Installer (MSI) traces..."));
        if ctx.is_cancelled() {
            return;
        }

        if let Some(guid) = app.msi_product_code.as_deref() {
            if let Some(compressed) = msi_guid_to_compressed(guid) {
                for sid in enum_subkeys(HKEY_LOCAL_MACHINE, INSTALLER_USERDATA, KEY_READ | KEY_WOW64_64KEY) {
                    if ctx.is_cancelled() {
                        return;
                    }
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
                            size_bytes: None,
                            reason: format!("MSI product registration ({guid})"),
                            risk: RiskLevel::Safe,
                            selected: true,
                            adjudication: None,
                        });
                    }
                    // Components may outlive the product key after an interrupted uninstall.
                    let path = format!(r"{INSTALLER_USERDATA}\{sid}\Components");
                    scan_component_references(&path, &compressed, ctx);
                }
            }
        }

        // Check `Installer\Folders` values pointing inside the removed app's InstallLocation.
        if let Some(loc) = &app.install_location {
            let loc_norm = normalize_path_str(loc);
            if loc_norm.len() > 6 {
                scan_installer_folders(&loc_norm, ctx);
            }
        }
    }
}

fn scan_component_references(path: &str, product: &str, ctx: &mut ScanContext<'_>) {
    let path_w = to_wide(path);
    let product_w = to_wide(product);
    let mut components = HKEY::default();
    if unsafe {
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(path_w.as_ptr()), 0,
            KEY_READ | KEY_WOW64_64KEY, &mut components)
    }.is_err() {
        return;
    }

    let mut index = 0;
    while !ctx.is_cancelled() {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(components, index, PWSTR(name.as_mut_ptr()), &mut length,
                None, PWSTR::null(), None, None)
        };
        if status.is_err() {
            break;
        }
        index += 1;
        let mut component = HKEY::default();
        if unsafe {
            RegOpenKeyExW(components, PCWSTR(name.as_ptr()), 0, KEY_READ | KEY_WOW64_64KEY,
                &mut component)
        }.is_err() {
            continue;
        }
        let matches = unsafe {
            let mut data_size = 0;
            let status = RegQueryValueExW(component, PCWSTR(product_w.as_ptr()), None, None,
                None, Some(&mut data_size));
            let _ = RegCloseKey(component);
            status.is_ok()
        };
        if matches {
            let component_name = String::from_utf16_lossy(&name[..length as usize]);
            let subkey = format!(r"{path}\{component_name}");
            // Only this product's value is eligible. Other products may use the same component.
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::RegistryValue,
                display_path: format!(r"HKLM\{subkey} -> {product}"),
                fs_path: None,
                reg_hive: Some(RegistryHive::Hklm),
                reg_subkey: Some(subkey),
                reg_value_name: Some(product.into()),
                task_name: None,
                size_bytes: None,
                reason: "Windows Installer component reference for this product".into(),
                risk: RiskLevel::Safe,
                selected: true,
                adjudication: None,
            });
        }
    }
    unsafe { let _ = RegCloseKey(components); }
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
    let mut name_buf = vec![0u16; 520];
    let loc_prefix = format!("{loc_norm}\\");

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
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_err() {
            continue;
        }

        let val_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let val_norm = val_name.trim_end_matches('\\').to_ascii_lowercase();
        if val_norm == loc_norm || val_norm.starts_with(&loc_prefix) {
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::RegistryValue,
                display_path: format!("HKLM\\{INSTALLER_FOLDERS} -> {val_name}"),
                fs_path: None,
                reg_hive: Some(RegistryHive::Hklm),
                reg_subkey: Some(INSTALLER_FOLDERS.to_string()),
                reg_value_name: Some(val_name),
                task_name: None,
                size_bytes: None,
                reason: "MSI Installer\\Folders path trace".into(),
                risk: RiskLevel::Safe,
                selected: true,
                adjudication: None,
            });
        }
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
}
