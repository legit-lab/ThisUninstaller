pub mod location;
pub mod pkgmgr;
pub(crate) mod portable;
pub mod registry;
pub mod shortcut;
pub mod uwp;
pub mod watcher;

use crate::error::CoreResult;
use crate::model::{AppEntry, RegistryView};
use std::collections::HashMap;

/// Use fresh, unfiltered ownership data, independent of cached or guessed UI locations.
pub fn resolve_target(path: &std::path::Path) -> CoreResult<AppEntry> {
    let registered = registry::load_registry_apps(true)?;
    let store = load_store_inventory(true)?;
    let known = registered.iter().chain(&store);
    let discovered = portable::load_portable_apps(known.clone());
    portable::resolve_target(path, known.chain(&discovered))
}

/// Loads and deduplicates Desktop (Win32 + MSI + unregistered Start Menu portable)
/// applications, annotating Winget/Scoop/Chocolatey ownership and Install Monitor traces.
pub fn load_desktop_inventory(include_system_components: bool) -> CoreResult<Vec<AppEntry>> {
    let store = load_store_inventory(true).unwrap_or_default();
    desktop_with_store(include_system_components, &store)
}

pub fn desktop_with_store(
    include_system_components: bool,
    store: &[AppEntry],
) -> CoreResult<Vec<AppEntry>> {
    let mut raw = registry::load_registry_apps(true)?;
    let portable_apps = portable::load_portable_apps(raw.iter().chain(store));
    if !include_system_components {
        raw.retain(|app| !app.is_system_component && app.has_native_uninstaller());
    }
    let mut deduped = deduplicate_apps(raw);
    pkgmgr::annotate_package_managers(&mut deduped);
    crate::monitor::annotate_traced_apps(&mut deduped);
    deduped.extend(portable_apps);
    deduped.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
    });
    Ok(deduped)
}

/// Loads Microsoft Store (UWP) applications via native WinRT `PackageManager`.
pub fn load_store_inventory(include_system_components: bool) -> CoreResult<Vec<AppEntry>> {
    uwp::load_store_apps(include_system_components)
}

/// Keeps the most complete entry when multiple registry views list the same application.
pub fn deduplicate_apps(entries: Vec<AppEntry>) -> Vec<AppEntry> {
    let mut by_key: HashMap<String, AppEntry> = HashMap::with_capacity(entries.len());

    for entry in entries {
        let dedup_key = format!(
            "{}|{}",
            entry.display_name.trim().to_ascii_lowercase(),
            entry
                .version
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        );

        match by_key.get(&dedup_key) {
            Some(existing) => {
                if item_quality_score(&entry) > item_quality_score(existing) {
                    by_key.insert(dedup_key, entry);
                }
            }
            None => {
                by_key.insert(dedup_key, entry);
            }
        }
    }

    by_key.into_values().collect()
}

fn item_quality_score(item: &AppEntry) -> u32 {
    let mut score = 0u32;
    if !item.is_system_component {
        score += 20;
    }
    if item.uninstall_string.is_some() {
        score += 10;
    }
    if item.install_location.as_ref().is_some_and(|p| p.is_dir()) {
        score += 8;
    }
    if item.display_icon.is_some() {
        score += 4;
    }
    if item.size_bytes.is_some() {
        score += 3;
    }
    if item.publisher.is_some() {
        score += 2;
    }
    if item.registry_view == Some(RegistryView::Native64) {
        score += 2;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppSource, RegistryHive};

    fn dummy(name: &str, view: RegistryView, has_loc: bool) -> AppEntry {
        AppEntry {
            id: format!("{name}-{view:?}"),
            display_name: name.into(),
            publisher: Some("Acme".into()),
            version: Some("1.0".into()),
            install_date: None,
            size_bytes: None,
            size_verified: false,
            install_location: has_loc.then(std::env::temp_dir),
            display_icon: None,
            uninstall_string: Some("uninstall.exe".into()),
            quiet_uninstall_string: None,
            modify_path: None,
            url_info_about: None,
            source: AppSource::DesktopWin32,
            is_system_component: false,
            registry_hive: Some(RegistryHive::Hklm),
            registry_view: Some(view),
            registry_key_path: None,
            msi_product_code: None,
            package_full_name: None,
            package_family_name: None,
            package_apps: Vec::new(),
            pkg_manager: None,
            is_traced: false,
            target_file: None,
            source_shortcut: None,
        }
    }

    #[test]
    fn prefers_richer_native64_entry_on_duplicate() {
        let wow = dummy("SampleApp", RegistryView::Wow6432, false);
        let x64 = dummy("SampleApp", RegistryView::Native64, true);
        let deduped = deduplicate_apps(vec![wow, x64]);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].registry_view, Some(RegistryView::Native64));
    }

    #[test]
    fn loads_live_windows_desktop_and_store_inventories() {
        let t0 = std::time::Instant::now();
        let desktop = load_desktop_inventory(false).expect("desktop registry inventory");
        let desktop_ms = t0.elapsed().as_millis();

        let t1 = std::time::Instant::now();
        let store = load_store_inventory(false).expect("winrt store inventory");
        let store_ms = t1.elapsed().as_millis();

        println!(
            "LIVE BENCHMARK -> Desktop: {} apps in {} ms | Store (WinRT): {} apps in {} ms",
            desktop.len(),
            desktop_ms,
            store.len(),
            store_ms
        );
        assert!(
            !desktop.is_empty(),
            "expected at least one installed desktop app"
        );
    }
}
