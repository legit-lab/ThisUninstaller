use crate::inventory::location::is_generic_or_protected_dir;
use crate::model::RegistryHive;
use std::path::Path;

/// Generic discovery skips OS-managed trees. Dedicated scanners handle individual registrations.
pub const EXCLUDED_REGISTRY_PREFIXES: &[&str] = &[
    r"software\microsoft\windows\currentversion\sidebyside",
    r"software\microsoft\fusion",
    r"software\microsoft\windows\currentversion\installer",
    r"software\microsoft\.netframework",
    r"software\microsoft\windows\currentversion\component based servicing",
    r"software\classes",
    r"software\microsoft\windows",
    r"software\microsoft\windows nt",
    r"software\microsoft\directx",
    r"software\microsoft\cryptography",
    r"software\microsoft\ole",
    r"software\policies",
    r"software\clients",
    r"software\registeredapplications",
];

/// Well-known multi-product publisher names whose top-level folder or registry key
/// should never be auto-selected for deletion (marked `SharedComponent` instead).
pub const SHARED_PUBLISHER_NAMES: &[&str] = &[
    "microsoft",
    "google",
    "adobe",
    "apple",
    "jetbrains",
    "valve",
    "steam",
    "intel",
    "nvidia",
    "amd",
    "realtek",
    "mozilla",
    "oracle",
    "autodesk",
    "python",
    "nodejs",
    "github",
    "windows",
];

/// Returns `true` if a registry subkey falls inside an OS-critical excluded subtree.
pub fn is_excluded_registry_subkey(subkey: &str) -> bool {
    let norm = subkey
        .trim()
        .trim_start_matches('\\')
        .replace('/', "\\")
        .to_ascii_lowercase();

    if norm.is_empty() || norm == "software" || norm == r"software\wow6432node" {
        return true;
    }

    let without_wow = norm
        .strip_prefix(r"software\wow6432node\")
        .map(|rest| format!(r"software\{rest}"))
        .unwrap_or(norm);

    EXCLUDED_REGISTRY_PREFIXES.iter().any(|prefix| {
        without_wow
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
    })
}

/// Returns `true` if the token is a multi-product vendor name rather than a single app.
pub fn is_shared_publisher_token(token: &str) -> bool {
    let lower = token.trim().to_ascii_lowercase();
    SHARED_PUBLISHER_NAMES.contains(&lower.as_str())
}

/// Hard safety barrier evaluated immediately before deleting any filesystem path.
pub fn is_safe_fs_deletion_target(path: &Path) -> bool {
    !is_generic_or_protected_dir(path)
}

fn windows_registration(key: &str) -> Option<&str> {
    key.strip_prefix(r"software\")
        .map(|s| s.strip_prefix(r"wow6432node\").unwrap_or(s))?
        .strip_prefix(r"microsoft\windows\currentversion\")
}

pub(super) fn is_uninstall_entry(key: &str) -> bool {
    windows_registration(&key.to_ascii_lowercase())
        .and_then(|s| s.strip_prefix(r"uninstall\"))
        .is_some_and(|leaf| !leaf.is_empty() && !leaf.contains(['\\', '\0', '\n', '\r']))
}

pub(super) fn can_remove_registration(hive: RegistryHive, key: &str, value: Option<&str>) -> bool {
    if key.split('\\').any(str::is_empty)
        || key.contains(['\0', '\r', '\n'])
        || value.is_some_and(|v| v.contains(['\0', '\r', '\n']))
    {
        return false;
    }
    if !is_excluded_registry_subkey(key) {
        return true;
    }
    if hive == RegistryHive::Hklm && super::msi::is_installer_entry(key, value) {
        return true;
    }
    let lower = key.to_ascii_lowercase();
    if value.is_some() {
        return matches!(windows_registration(&lower), Some("run" | "runonce"));
    }
    if is_uninstall_entry(key) || super::registry_traces::is_app_path_key(&lower) {
        return true;
    }
    if hive == RegistryHive::Hkcu {
        return super::uwp::orphan_registration(key);
    }
    let Some((parent, leaf)) = lower.rsplit_once('\\') else {
        return false;
    };
    super::tasks_shell::HANDLER_ROOTS
        .iter()
        .any(|root| parent.eq_ignore_ascii_case(root))
        || (parent == r"software\classes\clsid"
            && leaf.len() == 38
            && leaf.starts_with('{')
            && leaf.ends_with('}')
            && crate::inventory::registry::msi_guid_to_compressed(leaf).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_registration_exceptions_are_limited_to_specific_leaves() {
        let h = RegistryHive::Hklm;
        let base = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
        let product = "0123456789ABCDEF0123456789ABCDEF";
        let user = format!(r"{base}\Installer\UserData\S-1-5-18");
        let component = format!(r"{user}\Components\{product}");
        assert!(!can_remove_registration(h, &component, None));
        assert!(can_remove_registration(h, &component, Some(product)));
        assert!(!can_remove_registration(h, &component, Some("unrelated")));
        assert!(can_remove_registration(
            h,
            &format!(r"{user}\Products\{product}"),
            None
        ));
        assert!(!can_remove_registration(
            h,
            &format!(r"{user}\Products"),
            None
        ));
        assert!(can_remove_registration(
            h,
            &format!(r"{base}\RunOnce"),
            Some("App")
        ));
        assert!(!can_remove_registration(
            h,
            &format!(r"{base}\RunOnce"),
            None
        ));
        assert!(!can_remove_registration(
            h,
            &format!(r"{base}\Policies"),
            Some("App")
        ));
        assert!(is_uninstall_entry(
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\App"
        ));
        assert!(!is_uninstall_entry(&format!(r"{base}\Uninstall\")));
        assert!(!can_remove_registration(
            h,
            r"Software\Policies\CurrentVersion\Uninstall\App",
            None
        ));
    }

    #[test]
    fn blocks_os_critical_registry_subtrees() {
        assert!(is_excluded_registry_subkey(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\SideBySide\Winners"
        ));
        assert!(is_excluded_registry_subkey(r"SOFTWARE\Microsoft\Fusion"));
        assert!(is_excluded_registry_subkey(r"Software\Classes\CLSID"));
        assert!(is_excluded_registry_subkey(
            r"SOFTWARE\WOW6432Node\Microsoft\.NETFramework"
        ));
        assert!(!is_excluded_registry_subkey(r"Software\7-Zip"));
    }

    #[test]
    fn identifies_shared_publishers() {
        assert!(is_shared_publisher_token("Microsoft"));
        assert!(is_shared_publisher_token("Adobe"));
        assert!(!is_shared_publisher_token("MyUniqueApp"));
    }
}
