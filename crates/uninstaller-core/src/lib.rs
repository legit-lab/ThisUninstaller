pub mod adjudicator;
pub mod backup;
pub mod cache;
pub mod error;
pub mod inventory;
pub mod jobs;
pub mod model;
pub mod monitor;
pub mod process;
pub mod scanner;
pub mod shell;
pub mod updater;
mod winrt;

// Windows runners can supply an 8.3 alias in TEMP. Exercise cleanup with a long
// drive path, keeping the production checks for aliases and redirection intact.
#[cfg(test)]
fn create_test_dir(label: &str) -> std::path::PathBuf {
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let path = temp.to_str().unwrap();
    let root = std::path::Path::new(path.strip_prefix(r"\\?\").unwrap_or(path));
    let dir = root.join(format!("thisuninstaller-{label}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

pub use adjudicator::jev::{JevAdjudicator, JevConfig};
pub use adjudicator::{DeterministicAdjudicator, LeftoverAdjudicator};
pub use backup::{
    backup_selected_registry_items, backups_dir, list_backups, restore_backup, BackupFileInfo,
};
pub use cache::InventoryCache;
pub use error::{CoreError, CoreResult};
pub use inventory::pkgmgr::{annotate_package_managers, uninstall_via_pkg_manager};
pub use inventory::resolve_target;
pub use inventory::watcher::spawn_registry_watcher;
pub use jobs::{spawn_enrichment, EnrichmentEvent};
pub use model::{
    format_bytes, AdjudicationInfo, AppEntry, AppId, AppSource, CleanupReport, IconRgba,
    LeftoverItem, LeftoverKind, PkgManager, RegistryHive, RegistryView, RiskLevel,
};
pub use monitor::{
    annotate_traced_apps, find_trace_for_app, load_all_traces, run_monitored_install, traces_dir,
    TracedInstallLog,
};
pub use process::tracker::{find_blocking_processes, terminate_processes, BlockingProcess};
pub use process::{run_modifier, run_uninstaller};
pub use scanner::{
    delete_leftovers_cancellable, delete_selected_leftovers, delete_selected_leftovers_with_backup,
    remove_uninstall_entry_only, scan_leftovers, ScanProgress,
};
pub use shell::{
    export_html, is_elevated, jump_to_registry, open_in_explorer, open_url, pick_installer_file,
    pick_target_file, pick_target_folder, relaunch_elevated, SingleInstanceGuard,
};
pub use updater::{
    check_for_updates, cleanup_previous_update_backup, detect_distribution_channel,
    download_verify_and_apply_update, DistributionChannel, ReleaseInfo, UpdateCheckOutcome,
    CURRENT_VERSION, GITHUB_RELEASES_URL, GITHUB_REPO_URL, ISSUES_URL, LICENSE_URL, PRIVACY_URL,
    STORE_UPDATES_URI,
};
