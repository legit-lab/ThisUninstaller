use crate::error::CoreResult;
use crate::model::{AppEntry, AppSource, RegistryHive, RegistryView};
use crate::shell::to_wide;
use std::path::PathBuf;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, FILETIME, SYSTEMTIME};
use windows::Win32::System::ApplicationInstallationAndServicing::MsiGetProductInfoW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Time::FileTimeToSystemTime;

const UNINSTALL_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

pub(crate) fn msi_product_property(product_code: &str, property: PCWSTR) -> Option<String> {
    let product = to_wide(product_code);
    let product = PCWSTR(product.as_ptr());
    let mut length = 0;
    let status = unsafe { MsiGetProductInfoW(product, property, PWSTR::null(), Some(&mut length)) };
    if (status != ERROR_SUCCESS.0 && status != ERROR_MORE_DATA.0) || length == 0 {
        return None;
    }
    length += 1;
    let mut value = vec![0u16; length as usize];
    let status = unsafe { MsiGetProductInfoW(product, property, PWSTR(value.as_mut_ptr()), Some(&mut length)) };
    (status == ERROR_SUCCESS.0).then(|| String::from_utf16_lossy(&value[..length as usize]))
}

/// Enumerates Win32 and MSI applications from HKLM (64-bit & 32-bit views) and HKCU.
pub fn load_registry_apps(include_system_components: bool) -> CoreResult<Vec<AppEntry>> {
    let mut apps = Vec::with_capacity(256);
    let native_is_32_bit = cfg!(target_arch = "x86") && {
        use windows::Win32::System::SystemInformation::{GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_INTEL, SYSTEM_INFO};
        let mut info = SYSTEM_INFO::default();
        unsafe {
            GetNativeSystemInfo(&mut info);
            info.Anonymous.Anonymous.wProcessorArchitecture == PROCESSOR_ARCHITECTURE_INTEL
        }
    };

    read_uninstall_root(
        HKEY_LOCAL_MACHINE,
        RegistryHive::Hklm,
        RegistryView::Native64,
        KEY_READ | KEY_WOW64_64KEY,
        include_system_components,
        &mut apps,
    );
    if !native_is_32_bit {
        read_uninstall_root(
            HKEY_LOCAL_MACHINE,
            RegistryHive::Hklm,
            RegistryView::Wow6432,
            KEY_READ | KEY_WOW64_32KEY,
            include_system_components,
            &mut apps,
        );
    }
    read_uninstall_root(
        HKEY_CURRENT_USER,
        RegistryHive::Hkcu,
        RegistryView::User,
        KEY_READ,
        include_system_components,
        &mut apps,
    );

    Ok(apps)
}

fn read_uninstall_root(
    root: HKEY,
    hive: RegistryHive,
    view: RegistryView,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
    include_system_components: bool,
    out: &mut Vec<AppEntry>,
) {
    let subkey_w = to_wide(UNINSTALL_SUBKEY);
    let mut parent_key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), 0, sam, &mut parent_key)
    }
    .is_err()
    {
        return;
    }

    let mut index = 0u32;
    let mut name_buf = vec![0u16; 256];

    loop {
        let mut name_len = name_buf.len() as u32;
        let mut last_write = FILETIME::default();
        let status = unsafe {
            RegEnumKeyExW(
                parent_key,
                index,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                Some(&mut last_write),
            )
        };
        index += 1;

        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_err() {
            continue;
        }

        let key_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let child_w = to_wide(&key_name);
        let mut child_key = HKEY::default();
        if unsafe {
            RegOpenKeyExW(
                parent_key,
                PCWSTR(child_w.as_ptr()),
                0,
                sam,
                &mut child_key,
            )
        }
        .is_err()
        {
            continue;
        }

        if let Some(entry) = parse_uninstall_entry(
            child_key,
            &key_name,
            hive,
            view,
            last_write,
            include_system_components,
        ) {
            out.push(entry);
        }

        unsafe {
            let _ = RegCloseKey(child_key);
        }
    }

    unsafe {
        let _ = RegCloseKey(parent_key);
    }
}

fn parse_uninstall_entry(
    hkey: HKEY,
    key_name: &str,
    hive: RegistryHive,
    view: RegistryView,
    last_write: FILETIME,
    include_system_components: bool,
) -> Option<AppEntry> {
    let display_name = read_reg_string(hkey, "DisplayName")?.trim().to_string();
    if display_name.is_empty() {
        return None;
    }

    let system_component = read_reg_dword(hkey, "SystemComponent").unwrap_or(0) == 1;
    let has_parent = read_reg_string(hkey, "ParentKeyName")
        .is_some_and(|s| !s.trim().is_empty());
    let release_type = read_reg_string(hkey, "ReleaseType").unwrap_or_default();
    let is_update = matches!(
        release_type.trim().to_ascii_lowercase().as_str(),
        "update" | "security update" | "hotfix" | "servicepack"
    );

    let is_hidden_component = system_component || has_parent || is_update;
    if is_hidden_component && !include_system_components {
        return None;
    }

    let uninstall_string = read_reg_string(hkey, "UninstallString")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let quiet_uninstall_string = read_reg_string(hkey, "QuietUninstallString")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // Entries with neither uninstall command nor modify path are usually stale/update placeholders.
    let modify_path = read_reg_string(hkey, "ModifyPath")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if uninstall_string.is_none() && quiet_uninstall_string.is_none() && !include_system_components {
        return None;
    }

    let windows_installer = read_reg_dword(hkey, "WindowsInstaller").unwrap_or(0) == 1;
    let msi_product_code = extract_msi_guid(key_name)
        .or_else(|| uninstall_string.as_deref().and_then(extract_msi_guid));
    let is_msi = windows_installer
        || uninstall_string
            .as_deref()
            .is_some_and(|u| u.to_ascii_lowercase().contains("msiexec"));

    let source = if is_msi {
        AppSource::DesktopMsi
    } else {
        AppSource::DesktopWin32
    };

    let estimated_size_bytes = read_reg_dword(hkey, "EstimatedSize")
        .filter(|&kb| kb > 0)
        .map(|kb| u64::from(kb) * 1024);

    // Try explicit InstallDate (`YYYYMMDD`), otherwise recover from key's LastWriteTime.
    let install_date = read_reg_string(hkey, "InstallDate")
        .and_then(|raw| normalize_install_date(&raw))
        .or_else(|| filetime_to_iso_date(last_write))
        .or_else(|| query_key_last_write_date(hkey));

    let is_browser_pwa = uninstall_string
        .as_deref()
        .is_some_and(|u| u.to_ascii_lowercase().contains("--uninstall-app-id="));

    let install_location = if is_browser_pwa {
        None
    } else {
        read_reg_string(hkey, "InstallLocation")
            .map(|s| s.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };

    let full_subkey = match view {
        RegistryView::Wow6432 => {
            format!(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{key_name}")
        }
        _ => format!(r"{UNINSTALL_SUBKEY}\{key_name}"),
    };

    let id = format!(
        "reg:{}:{:?}:{}",
        hive.short_name().to_ascii_lowercase(),
        view,
        key_name.to_ascii_lowercase()
    );

    Some(AppEntry {
        id,
        display_name,
        publisher: read_reg_string(hkey, "Publisher")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        version: read_reg_string(hkey, "DisplayVersion")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        install_date,
        size_bytes: estimated_size_bytes,
        size_verified: false,
        install_location,
        display_icon: read_reg_string(hkey, "DisplayIcon")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        uninstall_string,
        quiet_uninstall_string,
        modify_path,
        url_info_about: read_reg_string(hkey, "URLInfoAbout")
            .or_else(|| read_reg_string(hkey, "HelpLink"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        source,
        is_system_component: is_hidden_component,
        registry_hive: Some(hive),
        registry_view: Some(view),
        registry_key_path: Some(full_subkey),
        msi_product_code,
        package_full_name: None,
        package_family_name: None,
        package_apps: Vec::new(),
        pkg_manager: None,
        is_traced: false,
        target_file: None,
        source_shortcut: None,
    })
}

pub fn read_reg_string(hkey: HKEY, name: &str) -> Option<String> {
    let (raw, kind) = read_raw_string(hkey, name)?;
    Some(if kind == REG_EXPAND_SZ {
        expand_env_vars(&raw)
    } else {
        raw
    })
}

pub(crate) fn read_raw_string(hkey: HKEY, name: &str) -> Option<(String, REG_VALUE_TYPE)> {
    let name_w = to_wide(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;

    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut byte_len),
        )
    };
    if status.is_err() || byte_len == 0 || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize / 2) + 1];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    if status.is_err()
        || !byte_len.is_multiple_of(2)
        || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
    {
        return None;
    }
    let units = &buf[..byte_len as usize / 2];
    let raw = String::from_utf16(units).ok()?;
    let text = raw.trim_end_matches('\0');
    (!text.contains('\0')).then(|| (text.to_owned(), val_type))
}

pub fn read_reg_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let name_w = to_wide(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut value = 0u32;
    let mut byte_len = std::mem::size_of::<u32>() as u32;

    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut val_type),
            Some((&mut value as *mut u32).cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    if status.is_ok() && val_type == REG_DWORD {
        Some(value)
    } else {
        None
    }
}

fn query_key_last_write_date(hkey: HKEY) -> Option<String> {
    let mut ft = FILETIME::default();
    let status = unsafe {
        RegQueryInfoKeyW(
            hkey,
            PWSTR::null(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut ft),
        )
    };
    if status.is_ok() {
        filetime_to_iso_date(ft)
    } else {
        None
    }
}

fn filetime_to_iso_date(ft: FILETIME) -> Option<String> {
    if ft.dwLowDateTime == 0 && ft.dwHighDateTime == 0 {
        return None;
    }
    let mut st = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&ft, &mut st) }.is_ok() && st.wYear >= 1995 {
        Some(format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay))
    } else {
        None
    }
}

/// Normalizes `YYYYMMDD` or `YYYY-MM-DD` strings into `YYYY-MM-DD`.
pub fn normalize_install_date(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 8 {
        let y: u16 = digits[0..4].parse().ok()?;
        let m: u8 = digits[4..6].parse().ok()?;
        let d: u8 = digits[6..8].parse().ok()?;
        if (1995..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(format!("{y:04}-{m:02}-{d:02}"));
        }
    }
    None
}

/// Extracts a `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` GUID from text if present.
pub fn extract_msi_guid(input: &str) -> Option<String> {
    let start = input.find('{')?;
    let rest = &input[start..];
    let end = rest.find('}')?;
    let candidate = &rest[..=end];
    if candidate.len() == 38 && candidate.chars().filter(|&c| c == '-').count() == 4 {
        Some(candidate.to_ascii_uppercase())
    } else {
        None
    }
}

/// Converts a standard MSI GUID `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` into
/// Windows Installer's compressed 32-hex-char product code used under `Installer\UserData\...\Products`.
pub fn msi_guid_to_compressed(guid: &str) -> Option<String> {
    let clean = guid.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<&str> = clean.split('-').collect();
    if parts.len() != 5
        || !parts.iter().all(|part| part.bytes().all(|c| c.is_ascii_hexdigit()))
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }

    let mut out = String::with_capacity(32);
    // First 3 groups are reversed character-by-character.
    for group in &parts[0..3] {
        for ch in group.chars().rev() {
            out.push(ch.to_ascii_uppercase());
        }
    }
    // Last 2 groups swap each pair of nibbles (bytes).
    for group in &parts[3..5] {
        let (pairs, _) = group.as_bytes().as_chunks::<2>();
        for pair in pairs {
            out.push((pair[1] as char).to_ascii_uppercase());
            out.push((pair[0] as char).to_ascii_uppercase());
        }
    }
    Some(out)
}

pub(crate) fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Ok(val) = std::env::var(var_name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(var_name);
                    out.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_msi_guid_to_compressed_product_code() {
        let compressed = msi_guid_to_compressed("{12345678-ABCD-EF01-2345-6789ABCDEF01}").unwrap();
        assert_eq!(compressed, "87654321DCBA10FE32547698BADCFE10");
    }

    #[test]
    fn parses_dates_and_guids() {
        assert_eq!(normalize_install_date("20250914"), Some("2025-09-14".into()));
        assert_eq!(normalize_install_date("invalid"), None);
        assert_eq!(
            extract_msi_guid("MsiExec.exe /I{0A1B2C3D-1234-5678-9ABC-DEF012345678}"),
            Some("{0A1B2C3D-1234-5678-9ABC-DEF012345678}".into())
        );
    }
}
