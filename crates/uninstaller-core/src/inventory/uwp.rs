use crate::error::{CoreError, CoreResult};
use crate::model::{AppEntry, AppSource};
use crate::winrt::{activate, load_xml, WinRtScope};
use std::path::PathBuf;
use windows::core::{HSTRING, PCWSTR};
use windows::Management::Deployment::PackageManager;
use windows::Win32::UI::Shell::SHLoadIndirectString;

/// Enumerates installed Microsoft Store / UWP apps directly via native WinRT
/// `Windows.Management.Deployment.PackageManager` — zero PowerShell process overhead.
pub fn load_store_apps(include_system_components: bool) -> CoreResult<Vec<AppEntry>> {
    let _winrt = WinRtScope::enter();
    let manager = activate::<PackageManager>()?;
    let empty_sid = HSTRING::new();
    let packages = manager.FindPackagesByUserSecurityId(&empty_sid)?;

    let mut apps = Vec::with_capacity(128);
    for pkg in packages {
        if pkg.IsFramework().unwrap_or(false) || pkg.IsResourcePackage().unwrap_or(false) {
            continue;
        }
        let is_system = pkg.SignatureKind().ok().is_some_and(|k| k.0 == 4); // System signature
        if is_system && !include_system_components {
            continue;
        }

        let Ok(id_obj) = pkg.Id() else { continue };
        let full_name = id_obj.FullName().map(|s| s.to_string()).unwrap_or_default();
        if full_name.is_empty() {
            continue;
        }
        let family_name = id_obj
            .FamilyName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let pkg_name = id_obj.Name().map(|s| s.to_string()).unwrap_or_default();

        let display_name = pkg
            .DisplayName()
            .map(|s| s.to_string())
            .ok()
            .filter(|s| !s.trim().is_empty() && !s.starts_with("ms-resource:"))
            .unwrap_or_else(|| pkg_name.clone());

        let publisher = pkg
            .PublisherDisplayName()
            .map(|s| s.to_string())
            .ok()
            .filter(|s| !s.trim().is_empty() && !s.starts_with("ms-resource:"));

        let version = id_obj
            .Version()
            .ok()
            .map(|v| format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision));

        let install_location = pkg
            .InstalledLocation()
            .ok()
            .and_then(|folder| folder.Path().ok())
            .map(|p| PathBuf::from(p.to_string()));

        let display_icon = pkg
            .Logo()
            .ok()
            .and_then(|uri| uri.AbsoluteUri().ok())
            .map(|u| u.to_string())
            .and_then(|u| u.strip_prefix("file:///").map(|p| p.replace('/', "\\")))
            .filter(|p| PathBuf::from(p).exists());

        let install_date = install_location
            .as_deref()
            .and_then(folder_created_iso_date);

        // The start-menu list omits hidden entries such as shell extensions and CLI tools.
        let package_apps = install_location
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join("AppxManifest.xml")).ok())
            .and_then(|xml| manifest_names(&xml, &full_name).ok())
            .unwrap_or_default();
        apps.push(AppEntry {
            id: format!("uwp:{}", full_name.to_ascii_lowercase()),
            display_name,
            publisher,
            version,
            install_date,
            size_bytes: None,
            size_verified: false,
            install_location,
            display_icon,
            uninstall_string: None,
            quiet_uninstall_string: None,
            modify_path: None,
            url_info_about: None,
            source: AppSource::StoreUwp,
            is_system_component: is_system,
            registry_hive: None,
            registry_view: None,
            registry_key_path: None,
            msi_product_code: None,
            package_full_name: Some(full_name),
            package_family_name: Some(family_name),
            package_apps,
            pkg_manager: None,
            is_traced: false,
            target_file: None,
            source_shortcut: None,
        });
    }

    apps.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
    });
    Ok(apps)
}

fn manifest_names(xml: &str, full_name: &str) -> windows::core::Result<Vec<String>> {
    let doc = load_xml(xml)?;
    let nodes = doc.SelectNodes(&HSTRING::from(
        "/*[local-name()='Package']/*[local-name()='Applications']/*[local-name()='Application']",
    ))?;
    let title = HSTRING::from("*[local-name()='VisualElements']/@DisplayName");
    let id = HSTRING::from("@Id");
    let mut names = Vec::new();
    for node in nodes {
        let attr = |path: &HSTRING| {
            node.SelectSingleNode(path)
                .and_then(|n| n.InnerText())
                .ok()
                .map(|value| value.to_string())
                .filter(|s| !s.trim().is_empty())
        };
        if let Some(name) = attr(&title)
            .and_then(|s| resolve_title(full_name, &s))
            .or_else(|| attr(&id))
        {
            names.push(name);
        }
    }
    Ok(names)
}

fn resolve_title(full_name: &str, title: &str) -> Option<String> {
    let Some(key) = title.strip_prefix("ms-resource:") else {
        return Some(title.to_owned());
    };
    let uri = if key.starts_with("//") {
        title.to_owned()
    } else if key.contains('/') {
        format!("ms-resource:///{}", key.trim_start_matches('/'))
    } else {
        format!("ms-resource:///Resources/{key}")
    };
    let source = crate::shell::to_wide(format!("@{{{full_name}?{uri}}}"));
    let mut buf = [0u16; 1024];
    unsafe { SHLoadIndirectString(PCWSTR(source.as_ptr()), &mut buf, None) }.ok()?;
    let len = buf.iter().position(|&c| c == 0)?;
    (len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
}

#[test]
fn manifest_keeps_hidden_entries_and_repeated_names_without_reading_extensions() {
    let _scope = WinRtScope::enter();
    let xml = r#"<Package xmlns="urn:fixture" xmlns:uap="urn:uap"><Applications>
          <Application Id="Main"><uap:VisualElements DisplayName="Sample"/></Application>
          <Application Id="Shim"><uap:VisualElements AppListEntry="none" DisplayName="Sample"/></Application>
          <Application Id="Tool"/></Applications><Extensions><Application Id="Other"/></Extensions></Package>"#;
    assert_eq!(
        manifest_names(xml, "fixture").unwrap(),
        ["Sample", "Sample", "Tool"]
    );
    assert!(manifest_names("<!DOCTYPE Package><Package/>", "fixture").is_err());
}

/// Recheck the family, including newer versions installed since the inventory was loaded.
pub(crate) fn family_installed(family: &str) -> CoreResult<bool> {
    let _winrt = WinRtScope::enter();
    let packages = activate::<PackageManager>()?.FindPackagesByUserSecurityId(&HSTRING::new())?;
    for pkg in packages {
        if pkg
            .Id()?
            .FamilyName()?
            .to_string()
            .eq_ignore_ascii_case(family)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes a Microsoft Store / UWP package natively via `PackageManager::RemovePackageAsync`.
pub fn remove_store_app(package_full_name: &str) -> CoreResult<()> {
    let _winrt = WinRtScope::enter();
    let manager = activate::<PackageManager>()?;
    let full = HSTRING::from(package_full_name);
    let op = manager.RemovePackageAsync(&full)?;
    let result = op.get()?;
    let err = result.ExtendedErrorCode()?;
    if err.is_err() {
        let text = result
            .ErrorText()
            .map(|s| s.to_string())
            .unwrap_or_else(|_| format!("HRESULT 0x{:08X}", err.0 as u32));
        return Err(CoreError::ProcessLaunch {
            command: format!("RemovePackageAsync({package_full_name})"),
            reason: text,
        });
    }
    Ok(())
}

pub(super) fn folder_created_iso_date(path: &std::path::Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let time = meta.created().or_else(|_| meta.modified()).ok()?;
    let secs = time.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    unix_days_to_iso(secs / 86_400)
}

/// Howard Hinnant's civil-from-days algorithm (zero external date-crate overhead).
fn unix_days_to_iso(days_since_epoch: u64) -> Option<String> {
    let z = days_since_epoch as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    Some(format!("{year:04}-{m:02}-{d:02}"))
}
