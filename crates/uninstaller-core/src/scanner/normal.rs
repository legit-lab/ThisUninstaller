use crate::inventory::location::{
    is_generic_or_protected_dir, normalize_app_token, normalize_path_str, similarity,
};
use crate::inventory::shortcut::{collect_shortcut_paths, resolve_shortcut, shell_folder};
use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, AppSource, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::exclusions::{is_excluded_registry_subkey, is_shared_publisher_token};
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use crate::shell::to_wide;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_NO_MORE_ITEMS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, KEY_WOW64_64KEY,
};

/// Scans files, shortcuts and registry entries for desktop applications.
pub struct NormalScanner;

impl LeftoverScanner for NormalScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        // Browser PWAs (`--uninstall-app-id=`) share the host browser binary and profile.
        // Only check their own lingering Uninstall key and matching shortcuts so we never
        // touch the host browser or a separate native desktop installation of the same name.
        if app.is_browser_pwa() {
            ctx.report(ScanProgress::new(40, "Checking web app shortcuts..."));
            if !ctx.is_cancelled() {
                scan_shortcuts(app, ctx);
            }
            ctx.report(ScanProgress::new(
                80,
                "Checking web app uninstall registration...",
            ));
            if !ctx.is_cancelled() {
                if let (Some(hive), Some(subkey)) =
                    (app.registry_hive, app.registry_key_path.as_deref())
                {
                    if registry_key_exists(hive, subkey) {
                        ctx.push_item(LeftoverItem {
                            id: 0,
                            kind: LeftoverKind::RegistryKey,
                            display_path: format!("{}\\{subkey}", hive.short_name()),
                            fs_path: None,
                            reg_hive: Some(hive),
                            reg_subkey: Some(subkey.to_string()),
                            reg_value_name: None,
                            task_name: None,
                            env_path_entry: None,
                            size_bytes: None,
                            reason: "Remaining browser web-app uninstall entry".into(),
                            risk: RiskLevel::Safe,
                            selected: true,
                            adjudication: None,
                        });
                    }
                }
            }
            return;
        }

        // --- Stage 1: InstallLocation (or standalone portable target executable) ---
        ctx.report(ScanProgress::new(10, "Checking install directory..."));
        if ctx.is_cancelled() {
            return;
        }
        if let Some(loc) = &app.install_location {
            if loc.is_dir() && !is_generic_or_protected_dir(loc) {
                let sz = calculate_dir_size(loc, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: loc.display().to_string(),
                    fs_path: Some(loc.clone()),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: "Remaining installation directory".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        } else if let Some(target_file) = &app.target_file {
            if target_file.is_file() && !is_generic_or_protected_dir(target_file) {
                let sz = std::fs::metadata(target_file).ok().map(|m| m.len());
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::File,
                    display_path: target_file.display().to_string(),
                    fs_path: Some(target_file.clone()),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: "Standalone portable executable".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        // --- Stage 2: Start Menu & Desktop Shortcuts ---
        ctx.report(ScanProgress::new(
            28,
            "Scanning shortcuts, Quick Launch and Send To...",
        ));
        if ctx.is_cancelled() {
            return;
        }
        scan_shortcuts(app, ctx);
        if app.source == AppSource::Portable && app.install_location.is_none() {
            return;
        }

        // --- Stage 3: AppData / LocalAppData / ProgramData ---
        ctx.report(ScanProgress::new(
            48,
            "Scanning application data and user folders...",
        ));
        if ctx.is_cancelled() {
            return;
        }
        scan_app_data_folders(app, ctx);
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            scan_profile_folders(
                Path::new(&profile),
                shell_folder(windows::Win32::UI::Shell::CSIDL_PERSONAL),
                &app.display_name,
                ctx,
            );
        }

        // --- Stage 4: Lingering Uninstall Registry Key ---
        ctx.report(ScanProgress::new(
            62,
            "Checking uninstall registry entry...",
        ));
        if ctx.is_cancelled() {
            return;
        }
        if let (Some(hive), Some(subkey)) = (app.registry_hive, app.registry_key_path.as_deref()) {
            if registry_key_exists(hive, subkey) {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryKey,
                    display_path: format!("{}\\{subkey}", hive.short_name()),
                    fs_path: None,
                    reg_hive: Some(hive),
                    reg_subkey: Some(subkey.to_string()),
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: None,
                    reason: "Remaining uninstall registration entry".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        // --- Stage 5 & 6: Surgical HKCU\Software & HKLM\SOFTWARE scan ---
        ctx.report(ScanProgress::new(76, "Scanning HKCU\\Software..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_software_hive(app, RegistryHive::Hkcu, ctx);
        super::registry_traces::scan(app, RegistryHive::Hkcu, ctx);

        ctx.report(ScanProgress::new(90, "Scanning HKLM\\SOFTWARE..."));
        if ctx.is_cancelled() {
            return;
        }
        scan_software_hive(app, RegistryHive::Hklm, ctx);
        super::registry_traces::scan(app, RegistryHive::Hklm, ctx);
    }
}

fn scan_shortcuts(app: &AppEntry, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    let loc_prefix = app
        .install_location
        .as_deref()
        .filter(|path| !is_generic_or_protected_dir(path))
        .map(normalize_path_str)
        .filter(|s| s.len() > 6)
        .map(|s| format!("{s}\\"));

    // Recheck dropped shortcuts too, including ones outside the Start Menu and Desktop.
    let exe = app.target_file.as_deref().map(normalize_path_str);
    let links = collect_shortcut_paths();
    for lnk in links.iter().chain(app.source_shortcut.iter()) {
        if ctx.is_cancelled() {
            return;
        }
        if !lnk.is_file() {
            continue;
        }
        let info = resolve_shortcut(lnk);
        let target = info.as_ref().and_then(|i| i.target_path.as_deref());
        let target_matches = if app.is_browser_pwa() {
            let uninstall = app.uninstall_string.as_deref().unwrap_or_default();
            let args = info
                .as_ref()
                .and_then(|i| i.arguments.as_deref())
                .unwrap_or_default();
            let (browser, _) = crate::process::split_command_line(uninstall);
            target
                .and_then(Path::parent)
                .zip(Path::new(&browser).parent())
                .is_some_and(|(a, b)| {
                    a.is_absolute() && normalize_path_str(a) == normalize_path_str(b)
                })
                && pwa_shortcut_matches(uninstall, args)
        } else {
            target.is_some_and(|target| {
                let target = normalize_path_str(target);
                if app.source == AppSource::Portable && exe.is_some() {
                    return exe.as_ref() == Some(&target);
                }
                loc_prefix
                    .as_ref()
                    .is_some_and(|prefix| target.starts_with(prefix))
            })
        };

        let name_matches = app.source != AppSource::Portable
            && !app.is_browser_pwa()
            && !target.is_some_and(|t| t.is_file())
            && app_tok.len() >= 4
            && lnk
                .file_stem()
                .and_then(|s| s.to_str())
                .map(normalize_app_token)
                .is_some_and(|t| t.len() >= 4 && similarity(&app_tok, &t) >= 0.88);

        if target_matches || name_matches {
            let size_bytes = std::fs::metadata(lnk).ok().map(|m| m.len());
            let reason = if target_matches {
                "Shortcut pointing to the target application".into()
            } else {
                "Start Menu / Desktop shortcut".into()
            };
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::Shortcut,
                display_path: lnk.display().to_string(),
                fs_path: Some(lnk.clone()),
                reg_hive: None,
                reg_subkey: None,
                reg_value_name: None,
                task_name: None,
                env_path_entry: None,
                size_bytes,
                reason,
                risk: if target_matches {
                    RiskLevel::Safe
                } else {
                    RiskLevel::Uncertain
                },
                selected: target_matches,
                adjudication: None,
            });
        }
    }

    // 2. Also match dedicated Start Menu folders named after the application.
    if app.source == AppSource::Portable || app.is_browser_pwa() || app_tok.len() < 4 {
        return;
    }
    use windows::Win32::UI::Shell::{CSIDL_COMMON_PROGRAMS, CSIDL_PROGRAMS};
    for root in [CSIDL_PROGRAMS, CSIDL_COMMON_PROGRAMS]
        .into_iter()
        .filter_map(shell_folder)
    {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if ctx.is_cancelled() {
                return;
            }
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let folder_tok = normalize_app_token(name);
            if folder_tok.len() >= 4
                && !is_shared_publisher_token(&folder_tok)
                && similarity(&app_tok, &folder_tok) >= 0.88
                && !contains_unrelated_shortcuts(&path, loc_prefix.as_deref())
            {
                let size_bytes = calculate_dir_size(&path, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: path.display().to_string(),
                    fs_path: Some(path),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes,
                    reason: "Start Menu program folder".into(),
                    risk: RiskLevel::Uncertain,
                    selected: false,
                    adjudication: None,
                });
            }
        }
    }
}

fn contains_unrelated_shortcuts(dir: &Path, prefix: Option<&str>) -> bool {
    let Some(prefix) = prefix else { return true };
    let Ok(mut children) = std::fs::read_dir(dir) else {
        return true;
    };
    children.any(|entry| {
        let Ok(entry) = entry else { return true };
        let path = entry.path();
        if path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("desktop.ini"))
        {
            return false;
        }
        resolve_shortcut(&path)
            .and_then(|s| s.target_path)
            .is_none_or(|target| !normalize_path_str(&target).starts_with(prefix))
    })
}

fn pwa_shortcut_matches(command: &str, arguments: &str) -> bool {
    fn switch<'a>(args: &'a str, key: &str) -> Option<&'a str> {
        let mut quoted = false;
        args.split(|ch: char| {
            if ch == '"' {
                quoted = !quoted;
            }
            !quoted && ch.is_ascii_whitespace()
        })
        .find_map(|v| {
            v.trim_matches('"')
                .strip_prefix(key)
                .map(|s| s.trim_matches('"'))
        })
    }
    let Some(id) = switch(command, "--uninstall-app-id=") else {
        return false;
    };
    !id.is_empty()
        && switch(arguments, "--app-id=") == Some(id)
        && switch(command, "--profile-directory=") == switch(arguments, "--profile-directory=")
}

// Never turn arbitrary display text into a path or infer ownership of a profile container.
fn scan_profile_folders(
    profile: &Path,
    documents: Option<PathBuf>,
    name: &str,
    ctx: &mut ScanContext<'_>,
) {
    let token = normalize_app_token(name);
    if token.len() < 4
        || is_shared_publisher_token(&token)
        || matches!(
            token.as_str(),
            "config"
                | "cache"
                | "local"
                | "ssh"
                | "gnupg"
                | "aws"
                | "azure"
                | "kube"
                | "docker"
                | "cargo"
                | "rustup"
                | "nuget"
                | "m2"
                | "gradle"
                | "vscode"
                | "dotnet"
                | "android"
                | "credentials"
                | "passwords"
                | "keys"
                | "certificates"
                | "npmrc"
        )
    {
        return;
    }
    let roots = ["", ".config", ".cache", r".local\share"]
        .into_iter()
        .map(|base| (profile.join(base), base.is_empty()))
        .chain(documents.map(|path| (path, false)));
    for (root, dot_prefix) in roots {
        if ctx.is_cancelled() {
            return;
        }
        if !crate::inventory::portable::local_target(&root) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if ctx.is_cancelled() {
                return;
            }
            let leaf = entry.file_name();
            let Some(leaf) = leaf.to_str() else { continue };
            let candidate = if dot_prefix {
                let Some(s) = leaf.strip_prefix('.') else {
                    continue;
                };
                s
            } else {
                leaf
            };
            if !candidate.eq_ignore_ascii_case(&token)
                && !candidate.eq_ignore_ascii_case(name.trim())
            {
                continue;
            }
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir())
                || is_generic_or_protected_dir(&path)
                || !crate::inventory::portable::local_target(&path)
            {
                continue;
            }
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::Directory,
                display_path: path.display().to_string(),
                size_bytes: calculate_dir_size(&path, ctx.cancel),
                fs_path: Some(path),
                reg_hive: None,
                reg_subkey: None,
                reg_value_name: None,
                task_name: None,
                env_path_entry: None,
                reason: "Matching user profile directory. Review its contents before deleting."
                    .into(),
                risk: RiskLevel::Uncertain,
                selected: false,
                adjudication: None,
            });
        }
    }
}

// The data-folder matcher removes spaces and tests containment in both directions.
// Only the shorter name contributes to the five UTF-16 code-unit minimum.
fn data_name_matches(display: &str, folder: &str) -> bool {
    let display = display.replace(' ', "").to_lowercase();
    let folder = folder.replace(' ', "").to_lowercase();
    if display.contains("origins") && folder == "origin" {
        return false;
    }
    (folder.encode_utf16().count() >= 5 && display.contains(&folder))
        || (display.encode_utf16().count() >= 5 && folder.contains(&display))
}

// A different registered application with this exact name has a stronger claim than
// a substring of the current display name (for example Studio vs. Visual Studio Code).
fn other_app_names(app: &AppEntry) -> HashSet<String> {
    crate::inventory::registry::load_registry_apps(true)
        .unwrap_or_default()
        .into_iter()
        .filter(|other| other.id != app.id)
        .map(|other| normalize_app_token(&other.display_name))
        .collect()
}

fn icon_executable_name(app: &AppEntry) -> Option<String> {
    let dir = app.install_location.as_deref()?;
    if !dir.is_absolute() || is_generic_or_protected_dir(dir) {
        return None;
    }
    let icon = app.display_icon.as_deref()?.trim();
    let icon = icon
        .rsplit_once(',')
        .filter(|(_, idx)| idx.trim().parse::<i32>().is_ok())
        .map_or(icon, |(path, _)| path)
        .trim()
        .trim_matches('"');
    let path = Path::new(icon);
    if !path.extension()?.eq_ignore_ascii_case("exe")
        || !normalize_path_str(path).starts_with(&format!("{}\\", normalize_path_str(dir)))
    {
        return None;
    }
    let name = path.file_stem()?.to_str()?.to_lowercase();
    (!name.starts_with("unins")
        && !matches!(
            name.as_str(),
            "setup" | "update" | "launcher" | "installer" | "start" | "application"
        ))
    .then_some(name)
}

#[test]
fn profile_scan_only_suggests_exact_private_folders_for_review() {
    use std::sync::atomic::AtomicBool;
    let root = std::env::temp_dir().join(format!("thisuninstaller-profile-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for leaf in [
        ".chatty",
        ".chatty2",
        ".chatty-old",
        "Chatty",
        r".config\Chatty",
        r"Docs\Chatty",
        ".cargo",
        ".credentials",
    ] {
        std::fs::create_dir_all(root.join(leaf)).unwrap();
    }
    let mut ctx = ScanContext {
        cancel: &AtomicBool::new(false),
        items: Vec::new(),
        seen_paths: Default::default(),
        on_progress: &mut |_| {},
    };
    for name in ["Chatty", "Cargo", "Config", "Credentials"] {
        scan_profile_folders(&root, Some(root.join("Docs")), name, &mut ctx);
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(ctx.items.len(), 3);
    for leaf in [".chatty", r".config\Chatty", r"Docs\Chatty"] {
        assert!(ctx
            .items
            .iter()
            .any(|i| i.fs_path.as_ref() == Some(&root.join(leaf))
                && !i.selected
                && i.risk == RiskLevel::Uncertain));
    }
}

#[test]
fn data_matches_ignore_spaces_with_a_five_unit_minimum() {
    assert!(data_name_matches("Sample Editor Pro", "SampleEditor"));
    assert!(data_name_matches("Chatty", "Chatty Settings"));
    assert!(!data_name_matches("Editor Pro", "Edit"));
    assert!(!data_name_matches("Game Origins", "Origin"));
}

#[test]
fn web_app_links_must_match_both_app_and_full_profile_name() {
    let cmd = r#"browser.exe --profile-directory="Profile 1" --uninstall-app-id=abcd"#;
    assert!(pwa_shortcut_matches(
        cmd,
        r#"--app-id=abcd "--profile-directory=Profile 1""#
    ));
    assert!(!pwa_shortcut_matches(
        cmd,
        r#"--app-id=abcd --profile-directory="Profile 2""#
    ));
    assert!(!pwa_shortcut_matches(
        cmd,
        r#"--app-id=abcde --profile-directory="Profile 1""#
    ));
}

fn scan_app_data_folders(app: &AppEntry, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    if app_tok.len() < 4 {
        return;
    }
    let pub_tok = app
        .publisher
        .as_deref()
        .map(normalize_app_token)
        .filter(|s| s.len() >= 4);

    let other_names = other_app_names(app);
    let icon_name = icon_executable_name(app);
    let mut data_roots = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA", "ProgramData"] {
        if let Some(v) = std::env::var_os(var) {
            data_roots.push(PathBuf::from(v));
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let locallow = PathBuf::from(profile).join("AppData").join("LocalLow");
        if locallow.is_dir() {
            data_roots.push(locallow);
        }
    }

    for root in data_roots {
        if ctx.is_cancelled() || !root.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if ctx.is_cancelled() {
                return;
            }
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) || is_generic_or_protected_dir(&path) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let folder_tok = normalize_app_token(name);
            if folder_tok.len() < 4 || other_names.contains(&folder_tok) {
                continue;
            }

            let app_sim = similarity(&app_tok, &folder_tok);
            let publisher = pub_tok
                .as_ref()
                .is_some_and(|pt| similarity(pt, &folder_tok) >= 0.86);
            let partial = data_name_matches(&app.display_name, name);
            let executable_match = icon_name
                .as_deref()
                .is_some_and(|exe| exe.eq_ignore_ascii_case(name));
            if (app_sim >= 0.86 || executable_match || (partial && !publisher))
                && !is_shared_publisher_token(&folder_tok)
            {
                let sz = calculate_dir_size(&path, ctx.cancel);
                let (risk, selected) = if app_tok == folder_tok {
                    (RiskLevel::Safe, true)
                } else {
                    (RiskLevel::Uncertain, false)
                };
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: path.display().to_string(),
                    fs_path: Some(path),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: if executable_match && app_sim < 0.86 {
                        "Data folder matches the registered application executable".into()
                    } else if partial && app_sim < 0.86 {
                        "Partial application data folder name".into()
                    } else {
                        format!("Application data folder (match {:.0}%)", app_sim * 100.0)
                    },
                    risk,
                    selected,
                    adjudication: None,
                });
                continue;
            }

            // Check `<DataRoot>\<Publisher>\<App>` without ever flagging `<DataRoot>\<Publisher>` itself.
            if publisher || partial {
                scan_publisher_subfolder(&path, &app_tok, &app.display_name, &other_names, ctx);
            }
        }
    }
}

fn scan_publisher_subfolder(
    pub_dir: &Path,
    app_tok: &str,
    display: &str,
    other_names: &HashSet<String>,
    ctx: &mut ScanContext<'_>,
) {
    let Ok(entries) = std::fs::read_dir(pub_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if ctx.is_cancelled() {
            return;
        }
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || is_generic_or_protected_dir(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let sub_tok = normalize_app_token(name);
        if sub_tok.len() < 4 || other_names.contains(&sub_tok) {
            continue;
        }
        let sim = similarity(app_tok, &sub_tok);
        if pub_dir
            .file_name()
            .is_some_and(|v| v.eq_ignore_ascii_case("Microsoft"))
            && matches!(sub_tok.as_str(), "windows" | "office" | "visualstudio")
        {
            continue;
        }
        if sim >= 0.84 || data_name_matches(display, name) {
            let sz = calculate_dir_size(&path, ctx.cancel);
            let risk = if app_tok == sub_tok && !is_shared_publisher_token(&sub_tok) {
                RiskLevel::Safe
            } else {
                RiskLevel::Uncertain
            };
            ctx.push_item(LeftoverItem {
                id: 0,
                kind: LeftoverKind::Directory,
                display_path: path.display().to_string(),
                fs_path: Some(path),
                reg_hive: None,
                reg_subkey: None,
                reg_value_name: None,
                task_name: None,
                env_path_entry: None,
                size_bytes: sz,
                reason: format!("Publisher subfolder data (match {:.0}%)", sim * 100.0),
                risk,
                selected: risk.default_selected(),
                adjudication: None,
            });
        }
    }
}

fn scan_software_hive(app: &AppEntry, hive: RegistryHive, ctx: &mut ScanContext<'_>) {
    let app_tok = normalize_app_token(&app.display_name);
    if app_tok.len() < 4 {
        return;
    }
    let pub_tok = app
        .publisher
        .as_deref()
        .map(normalize_app_token)
        .filter(|s| s.len() >= 4);

    // Explicit WOW6432Node paths must use the same native view as backup and deletion.
    let sam = KEY_READ | KEY_WOW64_64KEY;

    let mut seen = HashSet::new();
    let hkey_root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };

    for prefix in ["SOFTWARE", r"SOFTWARE\WOW6432Node"] {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        for name in enum_subkeys(hkey_root, prefix, sam) {
            if ctx.is_cancelled() {
                return;
            }
            let full_subkey = format!("{prefix}\\{name}");
            if name.eq_ignore_ascii_case("WOW6432Node") || is_excluded_registry_subkey(&full_subkey)
            {
                continue;
            }
            let key_tok = normalize_app_token(&name);
            if key_tok.len() < 4 {
                continue;
            }

            let app_sim = similarity(&app_tok, &key_tok);
            if app_sim >= 0.88 && !is_shared_publisher_token(&key_tok) {
                if seen.insert(full_subkey.to_ascii_lowercase()) {
                    let risk = if app_tok == key_tok {
                        RiskLevel::Safe
                    } else {
                        RiskLevel::Uncertain
                    };
                    ctx.push_item(LeftoverItem {
                        id: 0,
                        kind: LeftoverKind::RegistryKey,
                        display_path: format!("{}\\{full_subkey}", hive.short_name()),
                        fs_path: None,
                        reg_hive: Some(hive),
                        reg_subkey: Some(full_subkey),
                        reg_value_name: None,
                        task_name: None,
                        env_path_entry: None,
                        size_bytes: None,
                        reason: format!("Software registry key (match {:.0}%)", app_sim * 100.0),
                        risk,
                        selected: risk.default_selected(),
                        adjudication: None,
                    });
                }
                continue;
            }

            // Look one level deeper under `<Publisher>\<App>`.
            if let Some(pt) = &pub_tok {
                if similarity(pt, &key_tok) >= 0.86 {
                    for sub_name in enum_subkeys(hkey_root, &full_subkey, sam) {
                        let nested = format!("{full_subkey}\\{sub_name}");
                        if is_excluded_registry_subkey(&nested) {
                            continue;
                        }
                        let sub_tok = normalize_app_token(&sub_name);
                        let sub_sim = similarity(&app_tok, &sub_tok);
                        if sub_sim >= 0.86 && seen.insert(nested.to_ascii_lowercase()) {
                            let risk = if app_tok == sub_tok && !is_shared_publisher_token(&sub_tok)
                            {
                                RiskLevel::Safe
                            } else {
                                RiskLevel::Uncertain
                            };
                            ctx.push_item(LeftoverItem {
                                id: 0,
                                kind: LeftoverKind::RegistryKey,
                                display_path: format!("{}\\{nested}", hive.short_name()),
                                fs_path: None,
                                reg_hive: Some(hive),
                                reg_subkey: Some(nested),
                                reg_value_name: None,
                                task_name: None,
                                env_path_entry: None,
                                size_bytes: None,
                                reason: format!(
                                    "Publisher software subkey (match {:.0}%)",
                                    sub_sim * 100.0
                                ),
                                risk,
                                selected: risk.default_selected(),
                                adjudication: None,
                            });
                        }
                    }
                }
            }
        }
    }
}

pub fn enum_subkeys(
    root: HKEY,
    subkey: &str,
    sam: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Vec<String> {
    let mut out = Vec::new();
    let subkey_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), 0, sam, &mut hkey) }.is_err() {
        return out;
    }

    let mut idx = 0u32;
    let mut buf = vec![0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        idx += 1;
        if status == ERROR_NO_MORE_ITEMS || status.is_err() {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    out
}

pub fn registry_key_exists(hive: RegistryHive, subkey: &str) -> bool {
    let root = match hive {
        RegistryHive::Hklm => HKEY_LOCAL_MACHINE,
        RegistryHive::Hkcu => HKEY_CURRENT_USER,
    };
    let w = to_wide(subkey);
    let mut hkey = HKEY::default();
    let ok = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(w.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    }
    .is_ok();
    if ok {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }
    ok
}
