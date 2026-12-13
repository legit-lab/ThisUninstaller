use crate::inventory::location::is_generic_or_protected_dir;
use crate::jobs::size::calculate_dir_size;
use crate::model::{AppEntry, LeftoverItem, LeftoverKind, RiskLevel};
use crate::monitor::find_trace_for_app;
use crate::scanner::normal::registry_key_exists;
use crate::scanner::{LeftoverScanner, ScanContext, ScanProgress};

/// Deterministic scanner backed by a saved Install Monitor trace (`TracedInstallLog`).
pub struct TracedScanner;

impl LeftoverScanner for TracedScanner {
    fn scan(&self, app: &AppEntry, ctx: &mut ScanContext<'_>) {
        let Some(trace) = find_trace_for_app(app) else {
            return;
        };

        ctx.report(ScanProgress::new(
            8,
            "Checking Install Monitor recorded traces...",
        ));

        for dir in trace.created_dirs {
            if ctx.is_cancelled() {
                return;
            }
            if dir.is_dir() && !is_generic_or_protected_dir(&dir) {
                let sz = calculate_dir_size(&dir, ctx.cancel);
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Directory,
                    display_path: dir.display().to_string(),
                    fs_path: Some(dir),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: "Exact folder recorded by Install Monitor".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        for lnk in trace.created_shortcuts {
            if ctx.is_cancelled() {
                return;
            }
            if lnk.exists() {
                let sz = std::fs::metadata(&lnk).ok().map(|m| m.len());
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::Shortcut,
                    display_path: lnk.display().to_string(),
                    fs_path: Some(lnk),
                    reg_hive: None,
                    reg_subkey: None,
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: sz,
                    reason: "Exact shortcut recorded by Install Monitor".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }

        for (hive, subkey) in trace.created_registry_keys {
            if ctx.is_cancelled() {
                return;
            }
            if registry_key_exists(hive, &subkey) {
                ctx.push_item(LeftoverItem {
                    id: 0,
                    kind: LeftoverKind::RegistryKey,
                    display_path: format!("{}\\{subkey}", hive.short_name()),
                    fs_path: None,
                    reg_hive: Some(hive),
                    reg_subkey: Some(subkey),
                    reg_value_name: None,
                    task_name: None,
                    env_path_entry: None,
                    size_bytes: None,
                    reason: "Exact registry key recorded by Install Monitor".into(),
                    risk: RiskLevel::Safe,
                    selected: true,
                    adjudication: None,
                });
            }
        }
    }
}
