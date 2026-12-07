use crate::model::AppEntry;
use std::path::{Path, PathBuf};

/// Checks whether a directory is a protected OS or shared container root that must
/// never be treated as an individual application's `InstallLocation`.
pub fn is_generic_or_protected_dir(path: &Path) -> bool {
    let norm = normalize_path_str(path);
    if norm.is_empty() || norm.len() <= 3 {
        return true; // e.g. "c:\"
    }

    let protected_roots = protected_container_dirs();
    if protected_roots.iter().any(|p| p == &norm) {
        return true;
    }

    // Never treat anything inside C:\Windows as an app install folder.
    if let Some(win_dir) = env_norm("SystemRoot").or_else(|| env_norm("WINDIR")) {
        if norm == win_dir || norm.starts_with(&format!("{win_dir}\\")) {
            return true;
        }
    }

    // Reject drive roots or direct Windows system folders.
    let tail = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    matches!(
        tail.as_str(),
        "program files"
            | "program files (x86)"
            | "common files"
            | "windows"
            | "system32"
            | "syswow64"
            | "appdata"
            | "roaming"
            | "local"
            | "locallow"
            | "programdata"
            | "temp"
            | "tmp"
            | "users"
            | "desktop"
            | "documents"
            | "downloads"
    )
}

fn protected_container_dirs() -> Vec<String> {
    let mut dirs = Vec::new();
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "PUBLIC",
        "SystemRoot",
        "TEMP",
        "TMP",
    ] {
        if let Some(v) = env_norm(var) {
            dirs.push(v);
        }
    }
    if let Some(local) = env_norm("LOCALAPPDATA") {
        dirs.push(format!("{local}\\programs"));
        dirs.push(format!("{local}\\microsoft"));
        dirs.push(format!("{local}\\packages"));
    }
    dirs
}

fn env_norm(var: &str) -> Option<String> {
    let raw = std::env::var_os(var)?;
    Some(normalize_path_str(Path::new(&raw)))
}

pub fn normalize_path_str(path: &Path) -> String {
    let s = path.to_string_lossy().trim().trim_matches('"').to_string();
    let s = s.replace('/', "\\");
    let trimmed = s.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{trimmed}\\").to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Multi-stage heuristic modeled on `CInstallLocationFinder::FindInstallLocation`:
/// 1. Validate existing `InstallLocation`
/// 2. Extract parent folder from `UninstallString` / `DisplayIcon`
/// 3. Match subdirectories of standard install roots via normalized token / Levenshtein distance
pub fn resolve_install_location(app: &AppEntry) -> Option<PathBuf> {
    // Browser PWAs (`--uninstall-app-id=`) live inside the host browser profile,
    // never treat the host browser's install folder as the PWA's own directory.
    if app.is_browser_pwa() {
        return None;
    }

    if let Some(loc) = &app.install_location {
        let cleaned = clean_candidate_path(loc);
        if cleaned.is_dir() && !is_generic_or_protected_dir(&cleaned) {
            return Some(cleaned);
        }
    }

    if let Some(uninstall) = &app.uninstall_string {
        if let Some(dir) = find_by_command_string(uninstall) {
            return Some(dir);
        }
    }

    if let Some(icon) = &app.display_icon {
        if let Some(dir) = find_by_icon_location(icon) {
            return Some(dir);
        }
    }

    find_by_display_name(&app.display_name, app.publisher.as_deref())
}

fn clean_candidate_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"').trim_end_matches('\\');
    PathBuf::from(trimmed)
}

/// Extracts an executable path from a command line and climbs out of shallow
/// `bin` / `uninstall` / `installer` folders to locate the app root.
pub fn find_by_command_string(cmd: &str) -> Option<PathBuf> {
    if cmd.to_ascii_lowercase().contains("--uninstall-app-id=") {
        return None;
    }
    let exe = extract_executable_path(cmd)?;
    let lower = exe.to_string_lossy().to_ascii_lowercase();
    if lower.contains("msiexec")
        || lower.contains("rundll32")
        || lower.contains("\\windows\\")
        || lower.contains("\\temp\\")
    {
        return None;
    }
    let file_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        file_name.as_str(),
        "brave.exe" | "chrome.exe" | "msedge.exe" | "opera.exe" | "vivaldi.exe" | "firefox.exe"
    ) {
        return None;
    }

    let parent = exe.parent()?;
    let candidate = climb_generic_subdir(parent);
    if candidate.is_dir() && !is_generic_or_protected_dir(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

fn find_by_icon_location(icon_spec: &str) -> Option<PathBuf> {
    let stripped = icon_spec
        .split(',')
        .next()
        .unwrap_or(icon_spec)
        .trim()
        .trim_matches('"');
    let path = PathBuf::from(stripped);
    if !path.exists() {
        return None;
    }
    let parent = if path.is_dir() {
        path.as_path()
    } else {
        path.parent()?
    };
    let candidate = climb_generic_subdir(parent);
    if candidate.is_dir() && !is_generic_or_protected_dir(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

fn climb_generic_subdir(dir: &Path) -> PathBuf {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(
        name.as_str(),
        "bin" | "bin64" | "x64" | "x86" | "uninstall" | "uninstaller" | "install" | "installer"
    ) || name.starts_with("app-")
    {
        if let Some(parent) = dir.parent() {
            if !is_generic_or_protected_dir(parent) {
                return parent.to_path_buf();
            }
        }
    }
    dir.to_path_buf()
}

/// Extracts the leading executable path from a quoted or unquoted Windows command line.
pub fn extract_executable_path(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let candidate = PathBuf::from(rest[..end].trim());
        return candidate.exists().then_some(candidate);
    }

    // Unquoted path: try splitting on common executable extensions first.
    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".msi", ".bat", ".cmd"] {
        if let Some(pos) = lower.find(ext) {
            let candidate = PathBuf::from(trimmed[..pos + ext.len()].trim());
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }

    let first = trimmed.split_whitespace().next()?;
    let candidate = PathBuf::from(first);
    candidate.exists().then_some(candidate)
}

/// Searches standard install directories (`Program Files`, `Program Files (x86)`,
/// `%LOCALAPPDATA%\Programs`) using exact match and Levenshtein similarity.
fn find_by_display_name(display_name: &str, publisher: Option<&str>) -> Option<PathBuf> {
    let target = normalize_app_token(display_name);
    if target.len() < 4 {
        return None;
    }

    let mut roots = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(v) = std::env::var_os(var) {
            roots.push(PathBuf::from(v));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Programs"));
    }

    let mut best: Option<(f64, PathBuf)> = None;
    let pub_token = publisher.map(normalize_app_token).filter(|s| s.len() >= 4);

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || is_generic_or_protected_dir(&path) {
                continue;
            }
            let Some(folder_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let folder_token = normalize_app_token(folder_name);
            if folder_token.len() < 3 {
                continue;
            }

            let sim = similarity(&target, &folder_token);
            if sim >= 0.84 && best.as_ref().is_none_or(|(b, _)| sim > *b) {
                best = Some((sim, path.clone()));
            }

            // Also check `<Root>\<Publisher>\<App>` when publisher folder matches.
            if let Some(pt) = &pub_token {
                if similarity(pt, &folder_token) >= 0.85 {
                    if let Ok(sub_entries) = std::fs::read_dir(&path) {
                        for sub in sub_entries.flatten() {
                            let sub_path = sub.path();
                            if !sub_path.is_dir() {
                                continue;
                            }
                            if let Some(sub_name) = sub_path.file_name().and_then(|n| n.to_str()) {
                                let sub_tok = normalize_app_token(sub_name);
                                let sub_sim = similarity(&target, &sub_tok);
                                if sub_sim >= 0.82 && best.as_ref().is_none_or(|(b, _)| sub_sim > *b)
                                {
                                    best = Some((sub_sim, sub_path));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    best.map(|(_, path)| path)
}

/// Strips version suffixes, architecture tags, and punctuation for stable matching.
/// Preserves leading numeric brand prefixes (e.g. `7-Zip` -> `7zip`, `1Password` -> `1password`).
pub fn normalize_app_token(name: &str) -> String {
    let mut cleaned = String::with_capacity(name.len());
    for (idx, word) in name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .enumerate()
    {
        let w = word.to_ascii_lowercase();
        if matches!(
            w.as_str(),
            "x64" | "x86" | "64bit" | "32bit" | "bit" | "inc" | "llc" | "corp" | "ltd"
        ) {
            continue;
        }
        // Drop standalone numeric version parts after the leading brand token.
        if idx > 0 && w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        cleaned.push_str(&w);
    }
    cleaned
}

/// Normalized Levenshtein similarity in `0.0..=1.0`.
pub fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein_distance(a, b);
    1.0 - (dist as f64 / max_len as f64)
}

pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1)
                .min(curr[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_and_container_roots() {
        assert!(is_generic_or_protected_dir(Path::new(r"C:\")));
        assert!(is_generic_or_protected_dir(Path::new(r"C:\Windows")));
        assert!(is_generic_or_protected_dir(Path::new(r"C:\Windows\System32")));
        assert!(is_generic_or_protected_dir(Path::new(r"C:\Program Files")));
        assert!(is_generic_or_protected_dir(Path::new(r"C:\Program Files (x86)")));
        assert!(!is_generic_or_protected_dir(Path::new(r"C:\Program Files\MyApp")));
    }

    #[test]
    fn levenshtein_and_normalization_work() {
        assert_eq!(levenshtein_distance("firefox", "firefox"), 0);
        assert_eq!(levenshtein_distance("kitten", "sitting"), 3);
        assert_eq!(normalize_app_token("7-Zip 24.08 (x64)"), "7zip");
        assert!(similarity("visualstudiocode", "visualstudiocode") > 0.99);
    }

    #[test]
    fn ignores_browser_pwa_uninstall_commands() {
        let cmd = r#""C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe" --profile-directory=Default --uninstall-app-id=pjibgclleladliembfgfagdaldikeohf"#;
        assert!(find_by_command_string(cmd).is_none());
    }
}
