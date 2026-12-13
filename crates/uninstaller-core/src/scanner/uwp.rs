use crate::inventory::uwp::family_installed;
use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::{enum_subkeys, registry_key_exists};
use crate::scanner::registry_traces::push_key;
use crate::scanner::tasks_shell::read_key_string;
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use std::path::PathBuf;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};

const LOCAL: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion";
const CONTRACTS: &str = r"Software\Classes\Extensions\ContractId";
const ACTIVATABLE: &str = r"Software\Classes\ActivatableClasses\Package";
const APP_VIEW: &str = r"Software\Microsoft\Windows\CurrentVersion\ApplicationView";
const SYNC: &str = r"Software\Microsoft\Windows\CurrentVersion\AppSync\DEH";
const CACHE: &str = r"Software\Classes\Local Settings\MrtCache";
const CLASSES: &str = r"Software\Classes";

/// Finds Microsoft Store package data and per-user registrations.
pub struct UwpScanner;

impl LeftoverScanner for UwpScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        ctx.report(ScanProgress::new(35, "Checking UWP package local data..."));
        if ctx.is_cancelled() {
            return;
        }

        let (Some(family), Some(full)) = (
            app.package_family_name.as_deref(),
            app.package_full_name.as_deref(),
        ) else {
            return;
        };
        if family_from_full(full).is_none_or(|f| !f.eq_ignore_ascii_case(family)) {
            return;
        }
        let risk = if app.is_system_component || family_installed(family).unwrap_or(true) {
            RiskLevel::SystemCritical
        } else {
            RiskLevel::Uncertain
        };
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let pkg_dir = PathBuf::from(local).join("Packages").join(family);
            if pkg_dir.is_dir() && crate::inventory::portable::local_target(&pkg_dir) {
                let sz = calculate_dir_size(&pkg_dir, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: pkg_dir.display().to_string(),
                    fs_path: Some(pkg_dir),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: "Remaining UWP package LocalState / settings folder".into(),
                    risk,
                    selected: false,
                    adjudication: None,
                });
            }
        }

        ctx.report(ScanProgress::new(
            75,
            "Checking UWP AppModel registry traces...",
        ));
        if ctx.is_cancelled() {
            return;
        }

        let children =
            |path: &str| enum_subkeys(HKEY_CURRENT_USER, path, KEY_READ | KEY_WOW64_64KEY);
        let mut keys = vec![
            format!(r"{LOCAL}\AppModel\Repository\Packages\{full}"),
            format!(r"{LOCAL}\AppModel\SystemAppData\{family}"),
            format!(r"{ACTIVATABLE}\{full}"),
            format!(r"{APP_VIEW}\{family}"),
            format!(r"{APP_VIEW}\{full}"),
        ];
        for contract in children(CONTRACTS) {
            keys.push(format!(r"{CONTRACTS}\{contract}\PackageId\{full}"));
        }
        for key in keys {
            if ctx.is_cancelled() {
                return;
            }
            if registry_key_exists(RegistryHive::Hkcu, &key) {
                push_key(
                    ctx,
                    RegistryHive::Hkcu,
                    key,
                    "Store package registration",
                    risk,
                );
            }
        }
        let mappings = format!(r"{LOCAL}\AppContainer\Mappings");
        for parent in [mappings.as_str(), SYNC, CLASSES, CACHE] {
            for leaf in children(parent) {
                if ctx.is_cancelled() {
                    return;
                }
                let key = format!(r"{parent}\{leaf}");
                if registration_owner(&key).is_some_and(|owner| owner.eq_ignore_ascii_case(family))
                {
                    push_key(
                        ctx,
                        RegistryHive::Hkcu,
                        key,
                        "Store package association",
                        risk,
                    );
                }
            }
        }
    }
}

fn family_from_full(full: &str) -> Option<String> {
    let parts: Vec<_> = full.split('_').collect();
    if parts.len() != 5
        || parts[0].is_empty()
        || parts[4].is_empty()
        || !full
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return None;
    }
    Some(format!("{}_{}", parts[0], parts[4]))
}

fn registration_owner(key: &str) -> Option<String> {
    let (parent, leaf) = key.rsplit_once('\\')?;
    if leaf.is_empty() {
        return None;
    }
    match parent {
        CLASSES
            if leaf
                .get(..4)
                .is_some_and(|s| s.eq_ignore_ascii_case("AppX")) =>
        {
            let id = read_key_string(
                HKEY_CURRENT_USER,
                &format!(r"{key}\Application"),
                "AppUserModelID",
            )?;
            let (family, app) = id.split_once('!')?;
            (!app.is_empty()).then(|| family.to_owned())
        }
        SYNC => read_key_string(HKEY_CURRENT_USER, key, "PFN"),
        CACHE => leaf
            .replace("%5c", "%5C")
            .split("%5C")
            .find_map(family_from_full),
        ACTIVATABLE => family_from_full(leaf),
        APP_VIEW => family_from_full(leaf).or_else(|| Some(leaf.to_owned())),
        _ => match parent.strip_prefix(LOCAL) {
            Some(r"\AppContainer\Mappings") => read_key_string(HKEY_CURRENT_USER, key, "Moniker"),
            Some(r"\AppModel\SystemAppData") => Some(leaf.to_owned()),
            Some(r"\AppModel\Repository\Packages") => family_from_full(leaf),
            _ if parent
                .strip_prefix(CONTRACTS)
                .is_some_and(|s| s.starts_with('\\') && s.ends_with(r"\PackageId")) =>
            {
                family_from_full(leaf)
            }
            _ => None,
        },
    }
}

pub(super) fn orphan_registration(key: &str) -> bool {
    registration_owner(key).is_some_and(|family| {
        family.contains('_') && matches!(family_installed(&family), Ok(false))
    })
}

pub(super) fn active_package_path(path: &std::path::Path) -> bool {
    use crate::inventory::location::normalize_path_str;
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let root = normalize_path_str(&PathBuf::from(local).join("Packages"));
    let normalized = normalize_path_str(path);
    normalized
        .strip_prefix(&root)
        .and_then(|tail| tail.strip_prefix('\\'))
        .and_then(|tail| tail.split('\\').next())
        .is_some_and(|family| family_installed(family).unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_identity_matches_encoded_cache_segments_and_contract_leaves_only() {
        let full = "Fixture.App_1.2.3.4_x64__abc123";
        let family = "Fixture.App_abc123";
        assert_eq!(
            registration_owner(&format!(r"{CONTRACTS}\Windows.File\PackageId\{full}")).as_deref(),
            Some(family)
        );
        assert_eq!(
            registration_owner(&format!(
                r"{CACHE}\C:%5cWindowsApps%5C{full}%5Cresources.pri"
            ))
            .as_deref(),
            Some(family)
        );
        assert!(registration_owner(&format!(r"{CONTRACTS}\Windows.File\PackageId")).is_none());
        assert!(registration_owner(&format!(r"{LOCAL}\AppModel\Repository\Packages")).is_none());
        assert!(family_from_full(r"..\Other_1.0.0.0_x64__abc123").is_none());
    }
}
