use super::location::{
    extract_executable_path, find_by_command_string, find_by_icon_location,
    is_generic_or_protected_dir, normalize_app_token, normalize_path_str,
};
use super::shortcut::{collect_start_menu_shortcut_paths, resolve_shortcut};
use crate::error::{CoreError, CoreResult};
use crate::model::{AppEntry, AppSource};
use crate::scanner::exclusions::is_shared_publisher_token;
use crate::shell::to_wide;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

fn invalid(message: &str) -> CoreError {
    CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    ))
}

fn stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim()
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|v| v.eq_ignore_ascii_case(ext))
}

fn within(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|s| s.starts_with('\\'))
}

// Reject network/device paths, traversal, short aliases and junctions before inferring ownership.
pub(crate) fn local_target(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    if !path.is_absolute()
        || !raw.as_bytes()[0].is_ascii_alphabetic()
        || raw.get(2..).is_none_or(|s| s.contains(':'))
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return false;
    }
    path.canonicalize().is_ok_and(|real| {
        let real = real.to_string_lossy();
        let real = real.strip_prefix(r"\\?\").unwrap_or(&real);
        normalize_path_str(Path::new(real)) == normalize_path_str(path)
    })
}

fn install_roots() -> Vec<String> {
    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Programs")))
        .map(|p| normalize_path_str(&p))
        .collect()
}

fn protected(path: &Path) -> bool {
    let norm = normalize_path_str(path);
    is_generic_or_protected_dir(path)
        || norm.split('\\').any(|part| {
            matches!(
                part,
                "windowsapps"
                    | "common files"
                    | "windows kits"
                    | "windows defender"
                    | "windows media player"
                    | "internet explorer"
                    | "hyper-v"
                    | "wsl"
                    | "windows nt"
                    | "windows powershell"
                    | "windows photo viewer"
                    | "windows mail"
                    | "modifiablewindowsapps"
                    | "$recycle.bin"
                    | "system volume information"
            )
        })
        || std::env::current_exe().is_ok_and(|p| within(&normalize_path_str(&p), &norm))
}

fn shared_dir(dir: &Path) -> bool {
    let leaf = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    protected(dir)
        || is_shared_publisher_token(&leaf)
        || matches!(
            leaf.as_str(),
            "bin"
                | "shims"
                | "tools"
                | "apps"
                | "programs"
                | "packages"
                | "portable"
                | "onedrive"
                | "music"
                | "pictures"
                | "videos"
                | "links"
                | "start menu"
                | "public"
        )
}

fn launcher(exe: &Path) -> bool {
    let name = stem(exe).to_ascii_lowercase();
    name.starts_with("unins")
        || matches!(
            name.as_str(),
            "cmd"
                | "powershell"
                | "pwsh"
                | "explorer"
                | "rundll32"
                | "msiexec"
                | "wscript"
                | "cscript"
                | "mshta"
                | "mmc"
                | "control"
                | "conhost"
                | "wt"
                | "wsl"
                | "wslg"
                | "python"
                | "pythonw"
                | "java"
                | "javaw"
                | "node"
                | "dotnet"
                | "chrome"
                | "chrome_proxy"
                | "msedge"
                | "msedge_proxy"
                | "brave"
                | "firefox"
                | "opera"
                | "vivaldi"
                | "setup"
                | "update"
                | "updater"
                | "crashpad_handler"
        )
}

fn shortcut_target(path: &Path) -> CoreResult<PathBuf> {
    let info = resolve_shortcut(path).ok_or_else(|| invalid("Cannot resolve shortcut"))?;
    if info.arguments.is_some() {
        return Err(invalid(
            "This shortcut passes arguments. Select the application directly.",
        ));
    }
    info.target_path
        .ok_or_else(|| invalid("The shortcut has no local target"))
}

fn validate_exe(path: &Path) -> CoreResult<()> {
    if !extension(path, "exe") {
        return Err(invalid(
            "Select an .exe, a direct .lnk shortcut or an application folder",
        ));
    }
    if !local_target(path) || !path.is_file() || protected(path) || launcher(path) {
        return Err(CoreError::ProtectedPath(path.to_owned()));
    }
    Ok(())
}

pub(crate) fn validate_entry(app: &AppEntry) -> CoreResult<()> {
    if let Some(dir) = &app.install_location {
        if !local_target(dir) || !dir.is_dir() || shared_dir(dir) {
            return Err(CoreError::ProtectedPath(dir.clone()));
        }
        if app.target_file.is_none() && has_script(dir) {
            return Ok(());
        }
    }
    let exe = app
        .target_file
        .as_deref()
        .ok_or_else(|| invalid("Missing portable executable"))?;
    if app
        .install_location
        .as_deref()
        .is_some_and(|dir| !within(&normalize_path_str(exe), &normalize_path_str(dir)))
    {
        return Err(CoreError::ProtectedPath(exe.to_owned()));
    }
    validate_exe(exe)
}

// Script-only tools are eligible only through explicit folder selection.
fn has_script(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|item| {
            item.file_type().is_ok_and(|kind| kind.is_file())
                && ["ps1", "cmd", "bat", "py"]
                    .iter()
                    .any(|ext| extension(&item.path(), ext))
        })
    })
}

pub(crate) fn verified_app_dir(app: &AppEntry) -> bool {
    let (Some(exe), Some(dir), Some(link)) = (
        &app.target_file,
        &app.install_location,
        &app.source_shortcut,
    ) else {
        return false;
    };
    dedicated_dir(exe, &install_roots()).as_ref() == Some(dir)
        && shortcut_target(link)
            .is_ok_and(|target| normalize_path_str(&target) == normalize_path_str(exe))
        && std::fs::read_dir(dir).is_ok_and(|entries| {
            entries.into_iter().all(|e| {
                e.is_ok_and(|e| {
                    !extension(&e.path(), "exe")
                        || normalize_path_str(&e.path()) == normalize_path_str(exe)
                })
            })
        })
}

// A lone executable in a shared folder never grants ownership of its parent.
fn dedicated_dir(exe: &Path, roots: &[String]) -> Option<PathBuf> {
    let parent = exe.parent()?;
    let dir = if matches!(
        parent.file_name()?.to_str()?.to_ascii_lowercase().as_str(),
        "bin" | "bin64" | "x64" | "x86" | "application"
    ) {
        parent.parent()?
    } else {
        parent
    };
    let norm = normalize_path_str(dir);
    if shared_dir(dir)
        || !roots.iter().any(|root| {
            norm.strip_prefix(root)
                .and_then(|s| s.strip_prefix('\\'))
                .is_some_and(|tail| !tail.is_empty() && tail.split('\\').count() <= 2)
        })
    {
        return None;
    }
    let token = normalize_app_token(dir.file_name()?.to_str()?);
    let exe_token = normalize_app_token(stem(exe));
    if token.len() < 3
        || !(token == exe_token
            || token == format!("{exe_token}app")
            || exe_token == format!("{token}app"))
    {
        return None;
    }
    Some(dir.to_owned())
}

/// Include hidden components and Store locations in the ownership check, even when hidden in the UI.
pub(super) fn load_portable_apps<'a>(known: impl Iterator<Item = &'a AppEntry>) -> Vec<AppEntry> {
    let mut dirs = HashSet::new();
    let mut names = HashSet::new();
    let mut files = HashSet::new();
    for app in known.filter(|a| !a.is_browser_pwa()) {
        names.insert(normalize_app_token(&app.display_name));
        if let Some(loc) = &app.install_location {
            if !is_generic_or_protected_dir(loc) {
                dirs.insert(normalize_path_str(loc));
            }
        }
        for command in [&app.uninstall_string, &app.quiet_uninstall_string]
            .into_iter()
            .flatten()
        {
            if let Some(path) = extract_executable_path(command) {
                files.insert(normalize_path_str(&path));
            }
            if let Some(dir) = find_by_command_string(command) {
                dirs.insert(normalize_path_str(&dir));
            }
        }
        if let Some(icon) = &app.display_icon {
            if let Some(dir) = find_by_icon_location(icon) {
                dirs.insert(normalize_path_str(&dir));
            }
        }
    }
    let roots = install_roots();
    let mut found = BTreeMap::new();
    let mut links = collect_start_menu_shortcut_paths();
    links.sort();
    for link in links {
        if !local_target(&link) {
            continue;
        }
        let Ok(exe) = shortcut_target(&link) else {
            continue;
        };
        let Some(dir) = dedicated_dir(&exe, &roots) else {
            continue;
        };
        let key = normalize_path_str(&dir);
        let name = stem(&link);
        if name.is_empty()
            || names.contains(&normalize_app_token(name))
            || files.contains(&normalize_path_str(&exe))
            || dirs.iter().any(|d| within(&key, d) || within(d, &key))
            || validate_exe(&exe).is_err()
        {
            continue;
        }
        found
            .entry(key)
            .or_insert_with(|| entry(&exe, Some(&dir), Some(link)));
    }
    found.into_values().collect()
}

/// Resolve a single picker/drop input before looking for registered owners. Never run the target.
pub(super) fn resolve_target<'a>(
    path: &Path,
    known: impl Iterator<Item = &'a AppEntry>,
) -> CoreResult<AppEntry> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(CoreError::ProtectedPath(path.to_owned()));
    }
    let path = std::path::absolute(path)?;
    if !local_target(&path) || protected(&path) {
        return Err(CoreError::ProtectedPath(path));
    }
    let link = (path.is_file() && extension(&path, "lnk")).then(|| path.clone());
    let target = if let Some(link) = &link {
        shortcut_target(link)?
    } else {
        path
    };
    let folder = link.is_none() && target.is_dir();
    if folder {
        if shared_dir(&target) {
            return Err(CoreError::ProtectedPath(target));
        }
    } else {
        validate_exe(&target)?;
    }
    let key = normalize_path_str(&target);
    let mut owner = None;
    let mut inferred = if folder {
        None
    } else {
        dedicated_dir(&target, &install_roots())
    };
    for app in known.filter(|a| !a.is_browser_pwa()) {
        let fallback;
        let dir = if let Some(loc) = app.install_location.as_deref() {
            loc
        } else if let Some(loc) = app
            .uninstall_string
            .as_deref()
            .and_then(find_by_command_string)
            .or_else(|| {
                app.quiet_uninstall_string
                    .as_deref()
                    .and_then(find_by_command_string)
            })
            .or_else(|| app.display_icon.as_deref().and_then(find_by_icon_location))
        {
            fallback = loc;
            &fallback
        } else {
            continue;
        };
        if is_generic_or_protected_dir(dir) {
            continue;
        }
        let root = normalize_path_str(dir);
        if inferred
            .as_deref()
            .is_some_and(|d| within(&root, &normalize_path_str(d)))
        {
            inferred = None;
        }
        if folder && key != root && within(&root, &key) {
            return Err(invalid(
                "This folder contains another installation. Select one application.",
            ));
        }
        if !within(&key, &root) {
            continue;
        }
        // Selecting a helper executable must not select a different portable program.
        if app.source == AppSource::Portable
            && key != root
            && app.target_file.as_deref().map(normalize_path_str).as_ref() != Some(&key)
        {
            inferred = None;
            continue;
        }
        if app.source == AppSource::StoreUwp
            || app.is_system_component
            || (app.source != AppSource::Portable && !app.has_native_uninstaller())
            || shared_dir(dir)
            || !local_target(dir)
            || owner.is_some()
        {
            return Err(invalid(
                "Shared or managed installation. Select the application in the list.",
            ));
        }
        owner = Some((app, dir.to_owned()));
    }
    if let Some((app, dir)) = owner {
        let mut matched = app.clone();
        matched.install_location = Some(dir);
        if link.is_some() {
            matched.source_shortcut = link;
        }
        return Ok(matched);
    }
    if folder {
        if let Some(exe) = crate::jobs::icon::pick_main_executable(&target) {
            validate_exe(&exe)?;
            return Ok(entry(&exe, Some(&target), None));
        }
        if has_script(&target) {
            return Ok(entry(&target, Some(&target), None));
        }
        return Err(invalid(
            "Select an application folder containing an executable or script",
        ));
    }
    Ok(entry(&target, inferred.as_deref(), link))
}

fn entry(target: &Path, dir: Option<&Path>, link: Option<PathBuf>) -> AppEntry {
    let exe = target.is_file().then_some(target);
    let resource = exe.and_then(version_resource);
    let value = |field| {
        resource
            .as_deref()
            .and_then(|buf| version_field(buf, field))
    };
    let display_name = link
        .as_deref()
        .map(stem)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| value("ProductName"))
        .unwrap_or_else(|| stem(target).to_owned());
    let root = dir.unwrap_or(target);
    AppEntry {
        id: format!("portable:{}", normalize_path_str(root)),
        display_name,
        publisher: value("CompanyName"),
        version: value("ProductVersion").or_else(|| value("FileVersion")),
        install_date: super::uwp::folder_created_iso_date(root),
        size_bytes: None,
        size_verified: false,
        install_location: dir.map(Path::to_owned),
        display_icon: exe.map(|p| p.display().to_string()),
        uninstall_string: None,
        quiet_uninstall_string: None,
        modify_path: None,
        url_info_about: None,
        source: AppSource::Portable,
        is_system_component: false,
        registry_hive: None,
        registry_view: None,
        registry_key_path: None,
        msi_product_code: None,
        package_full_name: None,
        package_family_name: None,
        package_apps: Vec::new(),
        pkg_manager: None,
        is_traced: false,
        target_file: exe.map(Path::to_owned),
        source_shortcut: link,
    }
}

fn version_resource(path: &Path) -> Option<Vec<u8>> {
    let path = to_wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), 0, size, buf.as_mut_ptr().cast()).ok()?;
        Some(buf)
    }
}

fn version_field(buf: &[u8], field: &str) -> Option<String> {
    // Translation length is in bytes, string lengths in UTF-16 code units.
    let query = |key: &str, unit: usize| {
        let key = to_wide(key);
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        unsafe {
            VerQueryValueW(
                buf.as_ptr().cast(),
                PCWSTR(key.as_ptr()),
                &mut ptr,
                &mut len,
            )
        }
        .ok()
        .ok()?;
        let offset = (ptr as usize).checked_sub(buf.as_ptr() as usize)?;
        buf.get(offset..)?.get(..(len as usize).checked_mul(unit)?)
    };
    let translations = query(r"\VarFileInfo\Translation", 1).unwrap_or_default();
    let pages = translations.as_chunks::<4>().0.iter().take(64).map(|p| {
        (
            u16::from_le_bytes([p[0], p[1]]),
            u16::from_le_bytes([p[2], p[3]]),
        )
    });
    for (lang, cp) in pages.chain([(0x409, 1200), (0x409, 1252), (0, 1200)]) {
        let key = format!(r"\StringFileInfo\{lang:04x}{cp:04x}\{field}");
        let Some(raw) = query(&key, 2) else { continue };
        let words: Vec<_> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .take_while(|&v| v != 0)
            .collect();
        let text = String::from_utf16_lossy(&words).trim().to_owned();
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scan_leftovers, DeterministicAdjudicator, LeftoverKind};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn root_inference_requires_a_dedicated_folder_and_a_component_boundary() {
        let roots = vec![r"d:\programs".to_string()];
        let infer = |path: &str| dedicated_dir(Path::new(path), &roots);
        assert_eq!(
            infer(r"D:\Programs\herdr-app\herdr-app.exe"),
            Some(PathBuf::from(r"D:\Programs\herdr-app"))
        );
        assert_eq!(
            infer(r"D:\Programs\Vendor\Editor\bin\Editor.exe"),
            Some(PathBuf::from(r"D:\Programs\Vendor\Editor"))
        );
        for path in [
            r"D:\Programs2\Editor\Editor.exe",
            r"D:\Programs\Tools\Tools.exe",
            r"D:\Programs\Vendor\Editor.exe",
            r"D:\Programs\WSL\wsl.exe",
            r"D:\Programs\Editor.exe",
        ] {
            assert_eq!(infer(path), None, "{path}");
        }
    }

    #[test]
    fn standalone_target_does_not_claim_siblings_or_same_named_application_data() {
        let dir = std::env::temp_dir().join(format!("tu-standalone-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("Discord.exe");
        let keep = dir.join("keep.txt");
        std::fs::write(&exe, b"MZ").unwrap();
        std::fs::write(&keep, b"keep").unwrap();
        assert!(resolve_target(&keep, std::iter::empty()).is_err());
        let app = resolve_target(&exe, std::iter::empty()).unwrap();
        assert!(app.install_location.is_none());
        let items = scan_leftovers(
            &app,
            Some(&DeterministicAdjudicator),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, LeftoverKind::File);
        assert_eq!(items[0].fs_path.as_deref(), Some(exe.as_path()));
        let report = crate::delete_selected_leftovers_with_backup("standalone", &items, false);
        assert_eq!(report.removed_count, 1);
        assert!(!exe.exists() && keep.is_file());
        std::fs::remove_file(keep).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn script_folder_is_review_only_and_does_not_require_an_exe() {
        let dir = std::env::temp_dir().join(format!("tu-script-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(resolve_target(&dir, std::iter::empty()).is_err());
        let script = dir.join("launch.ps1");
        std::fs::write(&script, b"fixture").unwrap();
        let app = resolve_target(&dir, std::iter::empty()).unwrap();
        let items = scan_leftovers(
            &app,
            Some(&DeterministicAdjudicator),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert!(items
            .iter()
            .any(|i| i.fs_path.as_ref() == Some(&dir) && !i.selected));
        std::fs::remove_file(script).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn explicit_folder_reuses_unique_owner_and_rejects_ambiguous_targets() {
        let dir = std::env::temp_dir().join(format!("tu-owner-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("Example.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let mut app = resolve_target(&dir, std::iter::empty()).unwrap();
        assert_eq!(app.install_location.as_ref(), Some(&dir));
        assert!(!app.has_native_uninstaller());
        let helper = dir.join("Helper.exe");
        std::fs::write(&helper, b"MZ").unwrap();
        let single = resolve_target(&helper, [&app].into_iter()).unwrap();
        assert_eq!(single.target_file.as_ref(), Some(&helper));
        assert!(single.install_location.is_none());
        std::fs::remove_file(helper).unwrap();
        app.source = AppSource::DesktopMsi;
        app.uninstall_string = Some("example".into());
        assert!(resolve_target(&exe, [&app].into_iter())
            .unwrap()
            .has_native_uninstaller());
        assert!(resolve_target(&exe, [&app, &app].into_iter()).is_err());
        app.is_system_component = true;
        assert!(resolve_target(&exe, [&app].into_iter()).is_err());
        app.is_system_component = false;
        app.source = AppSource::StoreUwp;
        assert!(resolve_target(&dir, [&app].into_iter()).is_err());
        assert!(resolve_target(&std::env::temp_dir(), std::iter::empty()).is_err());
        std::fs::remove_file(exe).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
