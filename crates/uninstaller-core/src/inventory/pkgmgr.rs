use crate::error::{CoreError, CoreResult};
use crate::inventory::location::{normalize_app_token, normalize_path_str};
use crate::model::{AppEntry, PkgManager};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

/// Fast, zero-subprocess detection of Winget, Scoop, and Chocolatey ownership
/// across the installed application inventory (<5 ms filesystem inspection).
pub fn annotate_package_managers(apps: &mut [AppEntry]) {
    let choco_pkgs = index_chocolatey_packages();
    let winget_pkgs = index_winget_packages();

    for app in apps {
        if app.is_browser_pwa() {
            continue;
        }

        // 1. Scoop: path contains `\scoop\apps\<pkg>\`
        if let Some(loc) = app.install_location.as_deref() {
            let norm = normalize_path_str(loc);
            if let Some(pos) = norm.find(r"\scoop\apps\") {
                let after = &norm[pos + r"\scoop\apps\".len()..];
                if let Some(pkg) = after.split('\\').next().filter(|s| !s.is_empty()) {
                    app.pkg_manager = Some(PkgManager::Scoop(pkg.to_string()));
                    continue;
                }
            }
        }

        // 2. Winget portable/package dir match
        let tok = normalize_app_token(&app.display_name);
        if let Some(loc) = app.install_location.as_deref() {
            let norm = normalize_path_str(loc);
            if let Some(pos) = norm.find(r"\microsoft\winget\packages\") {
                let after = &norm[pos + r"\microsoft\winget\packages\".len()..];
                if let Some(dir_name) = after.split('\\').next() {
                    let pkg_id = dir_name.split('_').next().unwrap_or(dir_name);
                    if !pkg_id.is_empty() {
                        app.pkg_manager = Some(PkgManager::Winget(pkg_id.to_string()));
                        continue;
                    }
                }
            }
        }
        if let Some(id) = winget_pkgs.get(&tok) {
            app.pkg_manager = Some(PkgManager::Winget(id.clone()));
            continue;
        }

        // 3. Chocolatey lib folder match
        if let Some(pkg) = choco_pkgs.get(&tok) {
            app.pkg_manager = Some(PkgManager::Chocolatey(pkg.clone()));
        }
    }
}

fn index_chocolatey_packages() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let root = std::env::var_os("ChocolateyInstall")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\chocolatey"))
        .join("lib");
    let Ok(entries) = std::fs::read_dir(root) else {
        return map;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            let tok = normalize_app_token(name);
            if tok.len() >= 4 {
                map.insert(tok, name.to_string());
            }
        }
    }
    map
}

fn index_winget_packages() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return map;
    };
    let root = PathBuf::from(local)
        .join("Microsoft")
        .join("WinGet")
        .join("Packages");
    let Ok(entries) = std::fs::read_dir(root) else {
        return map;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        if let Some(dir_name) = p.file_name().and_then(|n| n.to_str()) {
            let pkg_id = dir_name.split('_').next().unwrap_or(dir_name);
            // Match either full `Publisher.App` or `App` segment.
            let full_tok = normalize_app_token(pkg_id);
            if full_tok.len() >= 4 {
                map.insert(full_tok, pkg_id.to_string());
            }
            if let Some((_, short_name)) = pkg_id.rsplit_once('.') {
                let short_tok = normalize_app_token(short_name);
                if short_tok.len() >= 4 {
                    map.insert(short_tok, pkg_id.to_string());
                }
            }
        }
    }
    map
}

/// Runs the package manager's native uninstall command for a tracked package.
pub fn uninstall_via_pkg_manager(pm: &PkgManager) -> CoreResult<()> {
    let (program, args): (&str, Vec<&str>) = match pm {
        PkgManager::Winget(id) => (
            "winget.exe",
            vec!["uninstall", "--id", id.as_str(), "--exact", "--silent"],
        ),
        PkgManager::Scoop(name) => ("scoop.cmd", vec!["uninstall", name.as_str()]),
        PkgManager::Chocolatey(name) => ("choco.exe", vec!["uninstall", name.as_str(), "-y"]),
    };

    let status = Command::new(program)
        .args(&args)
        .status()
        .map_err(|e| CoreError::ProcessLaunch {
            command: format!("{program} {}", args.join(" ")),
            reason: e.to_string(),
        })?;

    if !status.success() {
        return Err(CoreError::ProcessLaunch {
            command: format!("{program} {}", args.join(" ")),
            reason: format!("Exited with status {status}"),
        });
    }
    Ok(())
}
