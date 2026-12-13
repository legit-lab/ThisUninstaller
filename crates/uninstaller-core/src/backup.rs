use crate::error::{CoreError, CoreResult};
use crate::model::{LeftoverItem, LeftoverKind, RegistryHive};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_BINARY, REG_DWORD, REG_EXPAND_SZ,
    REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};

const MAX_EXPORT_DEPTH: usize = 16;

#[derive(Debug, Clone)]
pub struct BackupFileInfo {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
}

/// Directory storing automatic pre-deletion `.reg` safety backups.
pub fn backups_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("thisuninstaller").join("backups")
}

/// Lists saved `.reg` backups newest-first.
pub fn list_backups() -> Vec<BackupFileInfo> {
    let dir = backups_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<BackupFileInfo> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("reg"))
            {
                return None;
            }
            let file_name = path.file_name()?.to_string_lossy().to_string();
            let size_bytes = e.metadata().ok().map(|m| m.len()).unwrap_or(0);
            Some(BackupFileInfo {
                path,
                file_name,
                size_bytes,
            })
        })
        .collect();
    out.sort_by(|a, b| b.file_name.cmp(&a.file_name));
    out
}

/// Restores a previously exported `.reg` backup via `reg.exe import`.
pub fn restore_backup(path: &Path) -> CoreResult<()> {
    let previous_path = crate::scanner::user_path();
    let status = Command::new("reg.exe")
        .arg("import")
        .arg(path)
        .status()
        .map_err(|e| CoreError::ProcessLaunch {
            command: format!("reg.exe import {}", path.display()),
            reason: e.to_string(),
        })?;
    if previous_path != crate::scanner::user_path() {
        crate::scanner::broadcast_environment_change();
    }
    if !status.success() {
        return Err(CoreError::Registry {
            path: path.display().to_string(),
            message: format!("reg.exe import exited with status {status}"),
        });
    }
    Ok(())
}

/// Exports all selected registry keys/values into a native UTF-16LE `.reg` file
/// (`Windows Registry Editor Version 5.00`) directly via Win32 APIs before deletion.
pub fn backup_selected_registry_items(
    label: &str,
    items: &[LeftoverItem],
) -> CoreResult<Option<PathBuf>> {
    let reg_items: Vec<&LeftoverItem> = items
        .iter()
        .filter(|i| i.selected && i.kind.is_registry())
        .collect();
    if reg_items.is_empty() {
        return Ok(None);
    }

    let mut content = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    let mut exported_keys = HashSet::new();
    let mut exported_values = HashSet::new();
    for item in reg_items {
        let backup_error = || CoreError::Registry {
            path: item.display_path.clone(),
            message: "Could not back up the registry item before deletion".into(),
        };
        let (Some(hive), Some(subkey)) = (item.reg_hive, item.reg_subkey.as_deref()) else {
            return Err(backup_error());
        };
        let root = match hive {
            RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
            RegistryHive::Hkcu => HKEY_CURRENT_USER,
        };
        let exported = match item.kind {
            LeftoverKind::RegistryKey => {
                let dedup = format!("{}\\{}", hive.as_str(), subkey).to_ascii_lowercase();
                !exported_keys.insert(dedup)
                    || export_key_recursive(root, hive, subkey, 0, &mut content)
            }
            LeftoverKind::RegistryValue | LeftoverKind::EnvironmentPath => {
                item.reg_value_name.as_deref().is_some_and(|name| {
                    let key = (
                        hive.as_str(),
                        subkey.to_ascii_lowercase(),
                        name.to_ascii_lowercase(),
                    );
                    !exported_values.insert(key)
                        || export_single_value(root, hive, subkey, name, &mut content)
                })
            }
            _ => false,
        };
        if !exported {
            return Err(backup_error());
        }
    }

    let dir = backups_dir();
    fs::create_dir_all(&dir)?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let safe_label: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(36)
        .collect();
    let file_path = dir.join(format!("{ts}_{safe_label}.reg"));

    // Encode as UTF-16LE with BOM (standard Windows RegEdit v5 format).
    let mut utf16_bytes = Vec::with_capacity(2 + content.len() * 2);
    utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in content.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&file_path, utf16_bytes)?;
    Ok(Some(file_path))
}

fn export_key_recursive(
    root: HKEY,
    hive: RegistryHive,
    subkey: &str,
    depth: usize,
    out: &mut String,
) -> bool {
    if depth > MAX_EXPORT_DEPTH || subkey.contains(['\0', '\r', '\n']) {
        return false;
    }
    let key_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(key_w.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    }
    .is_err()
    {
        return false;
    }

    out.push_str(&format!("[{}\\{subkey}]\r\n", hive.as_str()));

    // 1. Export all values of this key.
    let mut idx = 0u32;
    let mut name_buf = vec![0u16; 512];
    let mut data_buf = vec![0u8; 4096];
    loop {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut val_type = REG_VALUE_TYPE::default();

        let status = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                Some(&mut val_type.0),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_err() {
            if status == windows::Win32::Foundation::ERROR_MORE_DATA {
                if data_len as usize > data_buf.len() {
                    data_buf.resize(data_len as usize, 0);
                    continue;
                }
                if name_buf.len() < 16_384 {
                    name_buf.resize((name_buf.len() * 2).min(16_384), 0);
                    continue;
                }
            }
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return false;
        }
        idx += 1;
        let Some(val_name) = String::from_utf16(&name_buf[..name_len as usize])
            .ok()
            .filter(|name| !name.contains(['\0', '\r', '\n']))
        else {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return false;
        };
        format_reg_value(&val_name, val_type, &data_buf[..data_len as usize], out);
    }
    out.push_str("\r\n");

    // 2. Enumerate and recurse into child keys.
    let mut child_names = Vec::new();
    let mut k_idx = 0u32;
    let mut k_buf = vec![0u16; 260];
    loop {
        let mut k_len = k_buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                hkey,
                k_idx,
                PWSTR(k_buf.as_mut_ptr()),
                &mut k_len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        k_idx += 1;
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_err() {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return false;
        }
        let Ok(child) = String::from_utf16(&k_buf[..k_len as usize]) else {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return false;
        };
        child_names.push(child);
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }

    for child in child_names {
        let nested = format!("{subkey}\\{child}");
        if !export_key_recursive(root, hive, &nested, depth + 1, out) {
            return false;
        }
    }

    true
}

fn export_single_value(
    root: HKEY,
    hive: RegistryHive,
    subkey: &str,
    target_val: &str,
    out: &mut String,
) -> bool {
    if subkey.contains(['\0', '\r', '\n']) || target_val.contains(['\0', '\r', '\n']) {
        return false;
    }
    let key_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(key_w.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    }
    .is_err()
    {
        return false;
    }

    let val_w = to_wide(target_val);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut data_len = 0u32;
    let ok = unsafe {
        windows::Win32::System::Registry::RegQueryValueExW(
            hkey,
            PCWSTR(val_w.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut data_len),
        )
    }
    .is_ok();

    let mut wrote = false;
    if ok {
        let mut data_buf = vec![0u8; data_len as usize];
        if unsafe {
            windows::Win32::System::Registry::RegQueryValueExW(
                hkey,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        }
        .is_ok()
        {
            out.push_str(&format!("[{}\\{subkey}]\r\n", hive.as_str()));
            format_reg_value(target_val, val_type, &data_buf[..data_len as usize], out);
            out.push_str("\r\n");
            wrote = true;
        }
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    wrote
}

fn format_reg_value(name: &str, val_type: REG_VALUE_TYPE, data: &[u8], out: &mut String) {
    if name.is_empty() {
        out.push_str("@=");
    } else {
        out.push('"');
        out.push_str(&escape_reg_string(name));
        out.push_str("\"=");
    }

    match val_type {
        REG_SZ => {
            let units: Vec<u16> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            let string = units
                .strip_suffix(&[0])
                .and_then(|s| String::from_utf16(s).ok());
            if let Some(s) =
                string.filter(|s| data.len().is_multiple_of(2) && !s.contains(['\0', '\r', '\n']))
            {
                out.push('"');
                out.push_str(&escape_reg_string(&s));
                out.push_str("\"\r\n");
            } else {
                out.push_str("hex(1):");
                append_hex_bytes(data, out);
                out.push_str("\r\n");
            }
        }
        REG_DWORD if data.len() >= 4 => {
            let v = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            out.push_str(&format!("dword:{v:08x}\r\n"));
        }
        REG_BINARY => {
            out.push_str("hex:");
            append_hex_bytes(data, out);
            out.push_str("\r\n");
        }
        REG_EXPAND_SZ | REG_MULTI_SZ | REG_QWORD => {
            out.push_str(&format!("hex({:x}):", val_type.0));
            append_hex_bytes(data, out);
            out.push_str("\r\n");
        }
        _ => {
            out.push_str(&format!("hex({:x}):", val_type.0));
            append_hex_bytes(data, out);
            out.push_str("\r\n");
        }
    }
}

fn escape_reg_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            _ => out.push(ch),
        }
    }
    out
}

fn append_hex_bytes(data: &[u8], out: &mut String) {
    for (i, b) in data.iter().enumerate() {
        if i > 0 {
            out.push(',');
            if i % 24 == 0 {
                out.push_str("\\\r\n  ");
            }
        }
        out.push_str(&format!("{b:02x}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_reg_sz_and_dword_correctly() {
        let mut out = String::new();
        let sz_bytes: Vec<u8> = "C:\\Test\\App\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        format_reg_value("InstallDir", REG_SZ, &sz_bytes, &mut out);
        format_reg_value("Flags", REG_DWORD, &0x0000_002Au32.to_le_bytes(), &mut out);
        assert!(out.contains(r#""InstallDir"="C:\\Test\\App""#));
        assert!(out.contains(r#""Flags"=dword:0000002a"#));
        let multiline: Vec<_> = "one\r\ntwo\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        format_reg_value("Config", REG_SZ, &multiline, &mut out);
        assert!(out.contains(r#""Config"=hex(1):6f,00,6e,00,65,00,0d,00,0a,00"#));
    }
}
