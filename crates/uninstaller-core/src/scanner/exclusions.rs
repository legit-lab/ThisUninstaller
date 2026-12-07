use crate::inventory::location::is_generic_or_protected_dir;
use std::path::Path;

/// Registry subtrees excluded during leftover scanning.
/// Verified directly from `geek.exe` (`0x60c758`–`0x60c998`) to guarantee fast
/// millisecond registry scans and prevent OS corruption.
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
        .unwrap_or_else(|| norm.clone());

    EXCLUDED_REGISTRY_PREFIXES.iter().any(|prefix| {
        without_wow == *prefix || without_wow.starts_with(&format!(r"{prefix}\"))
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

#[cfg(test)]
mod tests {
    use super::*;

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
