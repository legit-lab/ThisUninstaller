use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RegistryHive, RiskLevel};
use crate::scanner::normal::registry_key_exists;
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};
use std::path::PathBuf;

/// Microsoft Store / UWP leftover scanner modeled on `CScannerMetro`.
pub struct UwpScanner;

impl LeftoverScanner for UwpScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        ctx.report(ScanProgress::new(35, "Checking UWP package local data..."));
        if ctx.is_cancelled() {
            return;
        }

        if let Some(family) = app.package_family_name.as_deref() {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let pkg_dir = PathBuf::from(local).join("Packages").join(family);
                if pkg_dir.is_dir() {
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
                        size_bytes: sz,
                        reason: "Remaining UWP package LocalState / settings folder".into(),
                        risk: RiskLevel::Safe,
                        selected: true,
                        adjudication: None,
                    });
                }
            }
        }

        ctx.report(ScanProgress::new(75, "Checking UWP AppModel registry traces..."));
        if ctx.is_cancelled() {
            return;
        }

        if let Some(full_name) = app.package_full_name.as_deref() {
            let repo_key = format!(
                r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\{full_name}"
            );
            if registry_key_exists(RegistryHive::Hkcu, &repo_key) {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryKey,
                    display_path: format!("HKCU\\{repo_key}"),
                    fs_path: None,
                    reg_hive: Some(RegistryHive::Hkcu),
                    reg_subkey: Some(repo_key),
                    reg_value_name: None,
                    task_name: None,
                    size_bytes: None,
                    reason: "Remaining UWP AppModel repository entry".into(),
                    risk: RiskLevel::Uncertain,
                    selected: false,
                    adjudication: None,
                });
            }
        }
    }
}
