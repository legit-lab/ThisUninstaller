use crate::language::text as tr;
use crate::theme::{apply_theme, install_system_fonts, Palette, ThemeMode};
use crate::views::app_table::{render_app_table, AppTableProps};
use crate::views::detail_bar::{render_detail_bar, StatusBarProps};
use crate::views::settings_modal::{
    render_settings_modal, AppSettings, SettingsAction, SettingsModalProps, SettingsTab,
    UpdateUiState,
};
use crate::views::titlebar::{
    apply_win11_rounded_corners, paint_frame_and_handle_resize, render_titlebar, TITLEBAR_HEIGHT,
};
use crate::views::toolbar::{render_toolbar, ToolbarProps};
use crate::views::wizard_modal::{render_wizard_modal, WizardAction, WizardStage, WizardState};
use crate::views::{ActiveTab, SortColumn, UiAction};
use crossbeam_channel::{unbounded, Receiver};
use egui::{ColorImage, TextureHandle, TextureOptions};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use uninstaller_core::cache::CachedAppMetrics;
use uninstaller_core::{
    backups_dir, check_for_updates, delete_leftovers_cancellable,
    detect_distribution_channel, download_verify_and_apply_update, export_html,
    find_blocking_processes, inventory, is_elevated,
    jump_to_registry, list_backups, open_in_explorer, open_url, pick_installer_file,
    pick_target_file, pick_target_folder, relaunch_elevated, resolve_target, restore_backup, run_modifier,
    run_monitored_install, run_uninstaller, scan_leftovers, spawn_enrichment,
    spawn_registry_watcher, terminate_processes, uninstall_via_pkg_manager, AppEntry, AppId,
    BackupFileInfo, BlockingProcess, CleanupReport, DeterministicAdjudicator, DistributionChannel,
    EnrichmentEvent, InventoryCache, JevAdjudicator, LeftoverAdjudicator, LeftoverItem,
    ReleaseInfo, ScanProgress, TracedInstallLog, UpdateCheckOutcome, CURRENT_VERSION,
};
use uninstaller_core::shell::{export_leftovers_html, open_uninstall_source, pick_html_report_file};
use uninstaller_core::scanner::remove_uninstall_entries;

enum InventoryMsg {
    DesktopLoaded(Vec<AppEntry>),
    StoreLoaded(Vec<AppEntry>),
    Error(String),
}

enum WizardMsg {
    TargetResolved(Box<AppEntry>, std::path::PathBuf),
    UninstallerStep(String),
    UninstallerDone,
    ScanProgress(ScanProgress),
    ScanFinished {
        items: Vec<LeftoverItem>,
        blocking_processes: Vec<BlockingProcess>,
        dry_preview: bool,
    },
    DeleteFinished(CleanupReport),
    MonitorStatus(String),
    MonitorFinished(TracedInstallLog),
    Failed(String),
    UninstallFailed { errors: Vec<String>, succeeded: Vec<AppEntry>, failed: Vec<AppEntry> },
}

enum UpdateMsg {
    Checked(Result<UpdateCheckOutcome, String>),
    InstallResult(Result<(), String>),
}

pub struct UninstallerApp {
    settings: AppSettings,
    active_tab: ActiveTab,
    search_query: String,
    selected_ids: HashSet<AppId>,
    anchor_id: Option<AppId>,

    desktop_apps: Vec<AppEntry>,
    store_apps: Vec<AppEntry>,
    cache: InventoryCache,
    startup_inventory: Vec<AppEntry>,
    recent_ids: HashSet<AppId>,
    brand_textures: Option<crate::icons::BrandTextures>,
    icons: HashMap<AppId, TextureHandle>,
    backups: Vec<BackupFileInfo>,

    is_loading_inventory: bool,
    is_enriching: bool,
    is_elevated: bool,
    win11_corners_applied: bool,
    tray: Option<crate::tray::TrayIcon>,
    distribution_channel: DistributionChannel,
    status_notice: Option<String>,
    show_settings: bool,
    settings_tab: SettingsTab,
    update_state: UpdateUiState,
    update_rx: Option<Receiver<UpdateMsg>>,

    inventory_rx: Option<Receiver<InventoryMsg>>,
    enrichment_rx: Option<Receiver<EnrichmentEvent>>,
    enrichment_cancel: Arc<AtomicBool>,

    watcher_rx: Receiver<()>,
    watcher_stop: Arc<AtomicBool>,

    wizard: Option<WizardState>,
    wizard_rx: Option<Receiver<WizardMsg>>,
    wizard_cancel: Arc<AtomicBool>,
    wizard_skip_wait: Arc<AtomicBool>,
    close_after_cleanup: bool,
}

impl Drop for UninstallerApp {
    fn drop(&mut self) {
        self.watcher_stop.store(true, AtomicOrdering::Relaxed);
        self.enrichment_cancel.store(true, AtomicOrdering::Relaxed);
        self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
        self.wizard_skip_wait.store(true, AtomicOrdering::Relaxed);
    }
}

impl UninstallerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_system_fonts(&cc.egui_ctx);

        let settings: AppSettings = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();

        let cache = InventoryCache::load();
        let desktop_apps = cache.desktop_apps.clone();
        let store_apps = cache.store_apps.clone();
        let startup_inventory = desktop_apps.iter().chain(&store_apps).cloned().collect();

        let (watcher_tx, watcher_rx) = unbounded();
        let watcher_stop = Arc::new(AtomicBool::new(false));
        spawn_registry_watcher(watcher_tx, watcher_stop.clone());

        let distribution_channel = detect_distribution_channel();
        let should_auto_check = settings.auto_check_updates
            && distribution_channel == DistributionChannel::Portable;

        let mut app = Self {
            settings,
            active_tab: if std::env::args().any(|arg| arg.eq_ignore_ascii_case("/store_apps")) { ActiveTab::Store } else { ActiveTab::Desktop },
            search_query: String::new(),
            selected_ids: HashSet::new(),
            anchor_id: None,
            desktop_apps,
            store_apps,
            cache,
            startup_inventory,
            recent_ids: HashSet::new(),
            brand_textures: crate::icons::load_brand_textures(&cc.egui_ctx),
            icons: HashMap::new(),
            backups: list_backups(),
            is_loading_inventory: false,
            is_enriching: false,
            is_elevated: is_elevated(),
            win11_corners_applied: false,
            tray: None,
            distribution_channel,
            status_notice: None,
            show_settings: false,
            settings_tab: SettingsTab::General,
            update_state: UpdateUiState::Idle,
            update_rx: None,
            inventory_rx: None,
            enrichment_rx: None,
            enrichment_cancel: Arc::new(AtomicBool::new(false)),
            watcher_rx,
            watcher_stop,
            wizard: None,
            wizard_rx: None,
            wizard_cancel: Arc::new(AtomicBool::new(false)),
            wizard_skip_wait: Arc::new(AtomicBool::new(false)),
            close_after_cleanup: false,
        };

        app.start_inventory_reload(cc.egui_ctx.clone());
        if should_auto_check {
            app.start_update_check(cc.egui_ctx.clone());
        }
        app
    }

    fn primary_selected_id(&self) -> Option<&str> {
        self.anchor_id
            .as_deref()
            .filter(|id| self.selected_ids.contains(*id))
            .or_else(|| self.selected_ids.iter().next().map(String::as_str))
    }

    fn start_inventory_reload(&mut self, ctx: egui::Context) {
        self.enrichment_cancel.store(true, AtomicOrdering::Relaxed);
        self.is_loading_inventory = true;
        self.is_enriching = false;
        self.status_notice = Some("Refreshing inventory...".into());

        let (tx, rx) = unbounded();
        self.inventory_rx = Some(rx);
        let include_sys = self.settings.show_system_components;

        std::thread::Builder::new()
            .name("load-inventory".into())
            .spawn(move || {
                let store = inventory::load_store_inventory(true);
                let desktop = inventory::desktop_with_store(
                    include_sys,
                    store.as_deref().unwrap_or_default(),
                );
                if let Ok(mut apps) = store {
                    apps.retain(|app| include_sys || !app.is_system_component);
                    let _ = tx.send(InventoryMsg::StoreLoaded(apps));
                } else if let Err(e) = store {
                    let _ = tx.send(InventoryMsg::Error(e.to_string()));
                }
                let _ = tx.send(match desktop {
                    Ok(apps) => InventoryMsg::DesktopLoaded(apps),
                    Err(e) => InventoryMsg::Error(e.to_string()),
                });
                ctx.request_repaint();
            })
            .ok();
    }

    fn start_enrichment(&mut self) {
        self.enrichment_cancel.store(true, AtomicOrdering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.enrichment_cancel = cancel.clone();

        let (tx, rx) = unbounded();
        self.enrichment_rx = Some(rx);
        self.is_enriching = true;

        let mut all = Vec::with_capacity(self.desktop_apps.len() + self.store_apps.len());
        all.extend(self.desktop_apps.iter().cloned());
        all.extend(self.store_apps.iter().cloned());
        spawn_enrichment(all, tx, cancel);
    }

    fn pump_background_messages(&mut self, ctx: &egui::Context) {
        // 0. Live Registry Watcher events
        let mut reg_changed = false;
        while self.watcher_rx.try_recv().is_ok() {
            reg_changed = true;
        }
        if reg_changed && !self.is_loading_inventory {
            self.start_inventory_reload(ctx.clone());
        }

        // 1. Inventory loading messages
        if let Some(rx) = self.inventory_rx.clone() {
            let mut got_desktop = false;
            let mut got_store = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    InventoryMsg::DesktopLoaded(mut apps) => {
                        self.cache.hydrate(&mut apps);
                        self.desktop_apps = apps;
                        self.cache.desktop_apps = self.desktop_apps.clone();
                        got_desktop = true;
                    }
                    InventoryMsg::StoreLoaded(mut apps) => {
                        self.cache.hydrate(&mut apps);
                        self.store_apps = apps;
                        self.cache.store_apps = self.store_apps.clone();
                        got_store = true;
                    }
                    InventoryMsg::Error(e) => {
                        self.status_notice = Some(format!("Load warning: {e}"));
                    }
                }
            }
            if got_desktop || got_store {
                if !self.startup_inventory.is_empty() {
                    self.recent_ids = recent_app_ids(&self.startup_inventory, self.desktop_apps.iter().chain(&self.store_apps));
                }
                self.is_loading_inventory = false;
                self.status_notice = None;
                let existing: HashSet<String> = self
                    .desktop_apps
                    .iter()
                    .chain(self.store_apps.iter())
                    .map(|a| a.id.clone())
                    .collect();
                self.selected_ids.retain(|id| existing.contains(id));
                if self
                    .anchor_id
                    .as_ref()
                    .is_some_and(|id| !existing.contains(id))
                {
                    self.anchor_id = None;
                }
                let _ = self.cache.save();
                self.start_enrichment();
            }
        }

        // 2. Background icon & size enrichment messages
        let mut enrichment_done = false;
        let mut dirty_cache = false;
        if let Some(rx) = self.enrichment_rx.clone() {
            for _ in 0..48 {
                let Ok(ev) = rx.try_recv() else { break };
                match ev {
                    EnrichmentEvent::LocationResolved { id, path } => {
                        if let Some(app) = self.find_app_mut(&id) {
                            app.install_location = Some(path.clone());
                        }
                        self.cache
                            .metrics
                            .entry(id)
                            .and_modify(|m| m.resolved_location = Some(path.clone()))
                            .or_insert(CachedAppMetrics {
                                size_bytes: None,
                                size_verified: false,
                                resolved_location: Some(path),
                                resolved_icon_path: None,
                                icon_unavailable: false,
                            });
                        dirty_cache = true;
                    }
                    EnrichmentEvent::SizeComputed { id, size_bytes } => {
                        if let Some(app) = self.find_app_mut(&id) {
                            app.size_bytes = Some(size_bytes);
                            app.size_verified = true;
                        }
                        self.cache
                            .metrics
                            .entry(id)
                            .and_modify(|m| {
                                m.size_bytes = Some(size_bytes);
                                m.size_verified = true;
                            })
                            .or_insert(CachedAppMetrics {
                                size_bytes: Some(size_bytes),
                                size_verified: true,
                                resolved_location: None,
                                resolved_icon_path: None,
                                icon_unavailable: false,
                            });
                        dirty_cache = true;
                    }
                    EnrichmentEvent::IconLoaded { id, icon } => {
                        let image = ColorImage::from_rgba_unmultiplied(
                            [icon.width as usize, icon.height as usize],
                            &icon.pixels,
                        );
                        let handle = ctx.load_texture(
                            format!("icon_{id}"),
                            image,
                            TextureOptions::LINEAR,
                        );
                        self.icons.insert(id, handle);
                    }
                    EnrichmentEvent::Finished => {
                        enrichment_done = true;
                    }
                }
            }
        }
        if enrichment_done {
            self.is_enriching = false;
            self.enrichment_rx = None;
            self.cache.desktop_apps = self.desktop_apps.clone();
            self.cache.store_apps = self.store_apps.clone();
            let _ = self.cache.save();
        } else if dirty_cache {
            ctx.request_repaint();
        }

        // 3. Wizard / Install Monitor messages
        if let Some(rx) = self.wizard_rx.clone() {
            while let Ok(msg) = rx.try_recv() {
                let mut should_reload = false;
                if let Some(wizard) = &mut self.wizard {
                    match msg {
                        WizardMsg::TargetResolved(app, path) => {
                            if app.has_native_uninstaller() {
                                wizard.app_name = app.display_name.clone();
                                wizard.stage = WizardStage::ConfirmTarget(app, path);
                            } else {
                                self.launch_wizard_flow(
                                    vec![*app], false, false, false, false, ctx.clone(),
                                );
                            }
                        }
                        WizardMsg::UninstallerStep(detail) => {
                            wizard.stage = WizardStage::RunningUninstaller { detail };
                        }
                        WizardMsg::UninstallerDone => {
                            wizard.stage = WizardStage::Scanning {
                                percent: 5,
                                message: "Starting leftover scan...".into(),
                            };
                            should_reload = true;
                        }
                        WizardMsg::ScanProgress(p) => {
                            wizard.stage = WizardStage::Scanning {
                                percent: p.percent,
                                message: p.message,
                            };
                        }
                        WizardMsg::ScanFinished {
                            items,
                            blocking_processes,
                            dry_preview,
                        } => {
                            wizard.stage = WizardStage::Review {
                                items,
                                blocking_processes,
                                dry_preview,
                            };
                        }
                        WizardMsg::DeleteFinished(report) => {
                            self.backups = list_backups();
                            wizard.stage = WizardStage::Done(report);
                            should_reload = true;
                            if self.close_after_cleanup {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        WizardMsg::MonitorStatus(status) => {
                            wizard.stage = WizardStage::MonitoringInstall { status };
                        }
                        WizardMsg::MonitorFinished(log) => {
                            wizard.stage = WizardStage::MonitorComplete(log);
                            should_reload = true;
                        }
                        WizardMsg::Failed(err) => {
                            wizard.stage = WizardStage::Failed(err);
                            should_reload = wizard.was_mutating;
                        }
                        WizardMsg::UninstallFailed { errors, succeeded, failed } => {
                            wizard.stage = WizardStage::UninstallFailed { errors, succeeded, failed };
                            should_reload = true;
                        }
                    }
                }
                if should_reload {
                    self.start_inventory_reload(ctx.clone());
                }
                ctx.request_repaint();
            }
        }

        // 4. Software update background messages
        if let Some(rx) = self.update_rx.clone() {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    UpdateMsg::Checked(Ok(UpdateCheckOutcome::UpToDate { .. })) => {
                        self.update_state = UpdateUiState::UpToDate;
                        self.update_rx = None;
                    }
                    UpdateMsg::Checked(Ok(UpdateCheckOutcome::ManagedByStore)) => {
                        self.update_state = UpdateUiState::Idle;
                        self.update_rx = None;
                    }
                    UpdateMsg::Checked(Ok(UpdateCheckOutcome::UpdateAvailable(rel))) => {
                        self.status_notice = Some(format!("Update available: v{}", rel.version));
                        self.update_state = UpdateUiState::Available(rel);
                        self.update_rx = None;
                    }
                    UpdateMsg::Checked(Err(err)) => {
                        self.update_state = UpdateUiState::Error(err);
                        self.update_rx = None;
                    }
                    UpdateMsg::InstallResult(Ok(())) => {
                        self.update_rx = None;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    UpdateMsg::InstallResult(Err(err)) => {
                        self.update_state = UpdateUiState::Error(err);
                        self.update_rx = None;
                    }
                }
                ctx.request_repaint();
            }
        }
    }

    fn start_update_check(&mut self, ctx: egui::Context) {
        if self.distribution_channel == DistributionChannel::MicrosoftStore {
            return;
        }
        self.update_state = UpdateUiState::Checking;
        let (tx, rx) = unbounded();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let res = check_for_updates(CURRENT_VERSION).map_err(|e| e.to_string());
            let _ = tx.send(UpdateMsg::Checked(res));
            ctx.request_repaint();
        });
    }

    fn start_update_install(&mut self, release: ReleaseInfo, ctx: egui::Context) {
        self.update_state = UpdateUiState::Installing;
        let (tx, rx) = unbounded();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let res = download_verify_and_apply_update(&release).map_err(|e| e.to_string());
            let _ = tx.send(UpdateMsg::InstallResult(res));
            ctx.request_repaint();
        });
    }

    fn find_app(&self, id: &str) -> Option<&AppEntry> {
        self.desktop_apps
            .iter()
            .chain(self.store_apps.iter())
            .find(|a| a.id == id)
    }

    fn find_app_mut(&mut self, id: &str) -> Option<&mut AppEntry> {
        self.desktop_apps
            .iter_mut()
            .chain(self.store_apps.iter_mut())
            .find(|a| a.id == id)
    }

    fn launch_wizard_flow(
        &mut self,
        apps: Vec<AppEntry>,
        run_native_uninstall: bool,
        quiet: bool,
        use_pkg_mgr: bool,
        dry_preview: bool,
        ctx: egui::Context,
    ) {
        if apps.is_empty() {
            return;
        }
        self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        let skip_wait = Arc::new(AtomicBool::new(false));
        self.wizard_cancel = cancel.clone();
        self.wizard_skip_wait = skip_wait.clone();

        let title = if apps.len() == 1 {
            apps[0].display_name.clone()
        } else {
            format!("Batch Uninstall ({} programs)", apps.len())
        };

        let has_any_native = apps.iter().any(|a| a.has_native_uninstaller());
        let effective_run_native = run_native_uninstall && has_any_native;

        let (tx, rx) = unbounded();
        self.wizard_rx = Some(rx);
        self.wizard = Some(WizardState {
            app_name: title,
            was_mutating: effective_run_native,
            stage: if effective_run_native {
                WizardStage::RunningUninstaller {
                    detail: format!("Uninstalling {}...", apps[0].display_name),
                }
            } else {
                WizardStage::Scanning {
                    percent: 5,
                    message: "Starting leftover scan...".into(),
                }
            },
        });

        let jev_cfg = self.settings.jev.clone();

        std::thread::Builder::new()
            .name("uninstall-wizard".into())
            .spawn(move || {
                if effective_run_native {
                    let mut succeeded = Vec::new();
                    let mut failed = Vec::new();
                    let mut errors = Vec::new();
                    for (idx, app) in apps.iter().enumerate() {
                        if cancel.load(AtomicOrdering::Relaxed) {
                            return;
                        }
                        if !app.has_native_uninstaller() {
                            succeeded.push(app.clone());
                            continue;
                        }
                        let step = if apps.len() > 1 {
                            format!(
                                "Uninstalling ({}/{}) {}...",
                                idx + 1,
                                apps.len(),
                                app.display_name
                            )
                        } else {
                            format!("Running native uninstaller for {}...", app.display_name)
                        };
                        let _ = tx.send(WizardMsg::UninstallerStep(step));
                        ctx.request_repaint();

                        let res = if use_pkg_mgr {
                            if let Some(pm) = &app.pkg_manager {
                                uninstall_via_pkg_manager(pm)
                            } else {
                                run_uninstaller(app, quiet, &cancel, &skip_wait)
                            }
                        } else {
                            run_uninstaller(app, quiet, &cancel, &skip_wait)
                        };

                        if cancel.load(AtomicOrdering::Relaxed) { return; }
                        match res {
                            Ok(()) => succeeded.push(app.clone()),
                            Err(error) => {
                                failed.push(app.clone());
                                errors.push(format!("{}: {error}", app.display_name));
                            }
                        }
                        skip_wait.store(false, AtomicOrdering::Relaxed);
                    }
                    if !failed.is_empty() {
                        let _ = tx.send(WizardMsg::UninstallFailed { errors, succeeded, failed });
                        ctx.request_repaint();
                        return;
                    }
                    let _ = tx.send(WizardMsg::UninstallerDone);
                    ctx.request_repaint();
                }

                let adjudicator: Box<dyn LeftoverAdjudicator> = if jev_cfg.is_ready() {
                    Box::new(JevAdjudicator::new(jev_cfg))
                } else {
                    Box::new(DeterministicAdjudicator)
                };

                let mut combined_items = Vec::new();
                let mut combined_blocking = Vec::new();
                let mut seen_paths = HashSet::new();

                for app in &apps {
                    if cancel.load(AtomicOrdering::Relaxed) {
                        return;
                    }
                    if !app.is_browser_pwa() {
                        if let Some(loc) = app.install_location.as_deref() {
                            combined_blocking.extend(find_blocking_processes(loc));
                        }
                    }
                    match scan_leftovers(app, Some(adjudicator.as_ref()), &cancel, |progress| {
                        let _ = tx.send(WizardMsg::ScanProgress(progress));
                        ctx.request_repaint();
                    }) {
                        Ok(items) => {
                            for mut item in items {
                                if seen_paths.insert(item.display_path.to_ascii_lowercase()) {
                                    item.id = (combined_items.len() as u64) + 1;
                                    combined_items.push(item);
                                }
                            }
                        }
                        Err(e) if apps.len() == 1 => {
                            let _ = tx.send(WizardMsg::Failed(e.to_string()));
                            ctx.request_repaint();
                            return;
                        }
                        Err(_) => {}
                    }
                }

                let _ = tx.send(WizardMsg::ScanFinished {
                    items: combined_items,
                    blocking_processes: combined_blocking,
                    dry_preview,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    fn launch_install_monitor(&mut self, ctx: egui::Context) {
        let Some(installer_path) = pick_installer_file() else {
            return;
        };

        self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.wizard_cancel = cancel.clone();

        let name = installer_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Setup")
            .to_string();

        let (tx, rx) = unbounded();
        self.wizard_rx = Some(rx);
        self.wizard = Some(WizardState {
            app_name: format!("Install Monitor — {name}"),
            was_mutating: true,
            stage: WizardStage::MonitoringInstall {
                status: "Preparing snapshot...".into(),
            },
        });

        std::thread::Builder::new()
            .name("install-monitor".into())
            .spawn(move || {
                match run_monitored_install(&installer_path, &cancel, |status| {
                    let _ = tx.send(WizardMsg::MonitorStatus(status));
                    ctx.request_repaint();
                }) {
                    Ok(log) => {
                        let _ = tx.send(WizardMsg::MonitorFinished(log));
                    }
                    Err(e) => {
                        let _ = tx.send(WizardMsg::Failed(e.to_string()));
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    fn launch_target_path(&mut self, path: std::path::PathBuf, ctx: egui::Context) {
        let (tx, rx) = unbounded();
        self.wizard_rx = Some(rx);
        self.wizard_cancel = Arc::new(AtomicBool::new(false));
        self.wizard = Some(WizardState {
            app_name: tr("Select a target", "Hedef seç").into(),
            was_mutating: false,
            stage: WizardStage::Scanning {
                percent: 1,
                message: tr(
                    "Checking installed applications…",
                    "Yüklü uygulamalar denetleniyor…",
                ).into(),
            },
        });
        std::thread::spawn(move || {
            let message = match resolve_target(&path) {
                Ok(app) => WizardMsg::TargetResolved(Box::new(app), path),
                Err(error) => WizardMsg::Failed(error.to_string()),
            };
            let _ = tx.send(message);
            ctx.request_repaint();
        });
    }

    fn execute_delete(&mut self, ctx: egui::Context) {
        let (label, items) = match &self.wizard {
            Some(WizardState {
                app_name,
                stage: WizardStage::Review { items, .. },
                ..
            }) => (app_name.clone(), items.clone()),
            _ => return,
        };

        if let Some(w) = &mut self.wizard {
            w.was_mutating = true;
            w.stage = WizardStage::Deleting { stopping: false };
        }
        let auto_backup = self.settings.auto_backup_registry;
        let cancel = self.wizard_cancel.clone();
        let (tx, rx) = unbounded();
        self.wizard_rx = Some(rx);

        std::thread::Builder::new()
            .name("leftover-delete".into())
            .spawn(move || {
                let report = delete_leftovers_cancellable(&label, &items, auto_backup, &cancel);
                let _ = tx.send(WizardMsg::DeleteFinished(report));
                ctx.request_repaint();
            })
            .ok();
    }

    fn handle_actions(
        &mut self,
        actions: Vec<UiAction>,
        visible_ids: &[AppId],
        ctx: &egui::Context,
    ) {
        for action in actions {
            if self.wizard.is_some() || self.show_settings {
                break;
            }
            match action {
                UiAction::SwitchTab(tab) => {
                    self.active_tab = tab;
                    self.selected_ids.clear();
                    self.anchor_id = None;
                }
                UiAction::Refresh => {
                    self.start_inventory_reload(ctx.clone());
                }
                UiAction::MonitorInstall => {
                    self.launch_install_monitor(ctx.clone());
                }
                UiAction::PickTargetFile => {
                    if let Some(path) = pick_target_file(tr(
                        "Select application or shortcut",
                        "Uygulama veya kısayol seç",
                    )) {
                        self.launch_target_path(path, ctx.clone());
                    }
                }
                UiAction::PickTargetFolder => {
                    if let Some(path) =
                        pick_target_folder(tr("Select application folder", "Uygulama klasörü seç"))
                    {
                        self.launch_target_path(path, ctx.clone());
                    }
                }
                UiAction::UninstallTargetPath(path) => {
                    self.launch_target_path(path, ctx.clone());
                }
                UiAction::ExportHtml => {
                    let Some(dest) = pick_html_report_file("installed_programs.html") else { continue; };
                    let apps = match self.active_tab {
                        ActiveTab::Desktop => &self.desktop_apps,
                        ActiveTab::Store => &self.store_apps,
                    };
                    match export_html(apps, &dest) {
                        Ok(()) => {
                            self.status_notice = Some(format!("Exported to {}", dest.display()));
                            let _ = open_in_explorer(&dest);
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Export failed: {e}"));
                        }
                    }
                }
                UiAction::OpenSettings => {
                    self.backups = list_backups();
                    if matches!(self.update_state, UpdateUiState::Available(_)) {
                        self.settings_tab = SettingsTab::Updates;
                    }
                    self.show_settings = true;
                }
                UiAction::ToggleTheme => {
                    self.settings.theme = match self.settings.effective_theme(ctx) {
                        ThemeMode::Dark => ThemeMode::Light,
                        ThemeMode::Light => ThemeMode::Dark,
                    };
                    self.settings.follow_system_theme = false;
                }
                UiAction::RelaunchAdmin => {
                    if relaunch_elevated().is_ok() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        self.status_notice = Some("Elevation cancelled or failed.".into());
                    }
                }
                UiAction::ToggleSort(col) => {
                    if self.settings.sort_column == col {
                        self.settings.sort_ascending = !self.settings.sort_ascending;
                    } else {
                        self.settings.sort_column = col;
                        self.settings.sort_ascending = col != SortColumn::Size && col != SortColumn::InstallDate;
                    }
                }
                UiAction::ResetColumns => {
                    self.settings.sort_column = SortColumn::Name;
                    self.settings.sort_ascending = true;
                    self.settings.column_offsets = [0.0; 5];
                }
                UiAction::ResizeColumn { index, delta } => self.settings.column_offsets[index] += delta,
                UiAction::SelectApp(id) => {
                    self.selected_ids.clear();
                    self.selected_ids.insert(id.clone());
                    self.anchor_id = Some(id);
                }
                UiAction::ToggleMultiSelect(id) => {
                    if !self.selected_ids.remove(&id) {
                        self.selected_ids.insert(id.clone());
                        self.anchor_id = Some(id);
                    }
                }
                UiAction::RangeSelect(target_id) => {
                    if let (Some(anchor), Some(end)) = (
                        self.anchor_id
                            .as_ref()
                            .and_then(|a| visible_ids.iter().position(|x| x == a)),
                        visible_ids.iter().position(|x| x == &target_id),
                    ) {
                        let (lo, hi) = if anchor <= end {
                            (anchor, end)
                        } else {
                            (end, anchor)
                        };
                        self.selected_ids.clear();
                        for id in &visible_ids[lo..=hi] {
                            self.selected_ids.insert(id.clone());
                        }
                    } else {
                        self.selected_ids.clear();
                        self.selected_ids.insert(target_id.clone());
                        self.anchor_id = Some(target_id);
                    }
                }
                UiAction::ClearSelection => {
                    self.selected_ids.clear();
                    self.anchor_id = None;
                }
                UiAction::BatchUninstall { quiet } => {
                    self.launch_wizard_flow(self.selected_apps(visible_ids), true, quiet, false, false, ctx.clone());
                }
                UiAction::BatchForceRemove => {
                    self.launch_wizard_flow(self.selected_apps(visible_ids), false, false, false, false, ctx.clone());
                }
                UiAction::BatchRemoveEntries => {
                    self.confirm_remove_entries(self.selected_apps(visible_ids));
                }
                UiAction::Uninstall { id, quiet } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        let run_native = app.has_native_uninstaller();
                        self.launch_wizard_flow(vec![app], run_native, quiet, false, false, ctx.clone());
                    }
                }
                UiAction::UninstallViaPkgMgr { id } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        self.launch_wizard_flow(vec![app], true, true, true, false, ctx.clone());
                    }
                }
                UiAction::Modify { id } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        let cancel = Arc::new(AtomicBool::new(false));
                        let ctx_clone = ctx.clone();
                        self.status_notice =
                            Some(format!("Running modifier for {}...", app.display_name));
                        std::thread::Builder::new()
                            .name("modify-app".into())
                            .spawn(move || {
                                let _ = run_modifier(&app, &cancel);
                                ctx_clone.request_repaint();
                            })
                            .ok();
                    }
                }
                UiAction::ForceRemove { id } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        self.launch_wizard_flow(vec![app], false, false, false, false, ctx.clone());
                    }
                }
                UiAction::RemoveEntryOnly { id } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        self.confirm_remove_entries(vec![app]);
                    }
                }
                UiAction::ScanLeftoversOnly { id } => {
                    if let Some(app) = self.find_app(&id).cloned() {
                        self.launch_wizard_flow(vec![app], false, false, false, true, ctx.clone());
                    }
                }
                UiAction::JumpToRegistry { id } => {
                    if let Some(app) = self.find_app(&id) {
                        if let (Some(hive), Some(subkey)) =
                            (app.registry_hive, app.registry_key_path.as_deref())
                        {
                            if let Err(e) = jump_to_registry(hive, subkey) {
                                self.status_notice = Some(format!("RegEdit error: {e}"));
                            }
                        }
                    }
                }
                UiAction::OpenInstallFolder { id } => {
                    if let Some(app) = self.find_app(&id) {
                        if let Some(loc) = &app.install_location {
                            if let Err(e) = open_in_explorer(loc) {
                                self.status_notice = Some(format!("Explorer error: {e}"));
                            }
                        }
                    }
                }
                UiAction::OpenStoreListing { id } => {
                    if let Some(family) = self.find_app(&id).and_then(|app| app.package_family_name.as_deref()) {
                        let url = format!("ms-windows-store://pdp/?PFN={}", url_encode_query(family));
                        if let Err(error) = open_url(&url) { self.status_notice = Some(error.to_string()); }
                    }
                }
                UiAction::OpenUninstallSource { id } => {
                    if let Some(app) = self.find_app(&id) {
                        if let Err(error) = open_uninstall_source(app) {
                            self.status_notice = Some(error.to_string());
                        }
                    }
                }
                UiAction::OpenWebsite { id } => {
                    if let Some(app) = self.find_app(&id) {
                        if let Some(url) = app.url_info_about.as_deref() {
                            let _ = open_url(url);
                        }
                    }
                }
                UiAction::GoogleSearch { id } => {
                    if let Some(app) = self.find_app(&id) {
                        let encoded = url_encode_query(&app.display_name);
                        let _ = open_url(&format!("https://www.google.com/search?q={encoded}"));
                    }
                }
                UiAction::CopyDetails { id } => {
                    if let Some(app) = self.find_app(&id) {
                        let summary = format!(
                            "{} | {} | {} | {}",
                            app.display_name,
                            app.version.as_deref().unwrap_or("-"),
                            app.publisher.as_deref().unwrap_or("-"),
                            app.install_location
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "-".into())
                        );
                        ctx.copy_text(summary);
                        self.status_notice = Some("Copied program details to clipboard.".into());
                    }
                }
            }
        }
    }

    fn filtered_sorted_indices(&self) -> Vec<usize> {
        let list = match self.active_tab {
            ActiveTab::Desktop => &self.desktop_apps,
            ActiveTab::Store => &self.store_apps,
        };
        let q = self.search_query.trim().to_lowercase();

        let mut indices: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                if q.is_empty() {
                    return true;
                }
                a.matches_name(&q)
                    || (a.source == uninstaller_core::AppSource::Portable && q == "portable")
                    || a.publisher
                        .as_deref()
                        .is_some_and(|p| p.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();

        indices.sort_by(|&ai, &bi| {
            let a = &list[ai];
            let b = &list[bi];
            let ord = match self.settings.sort_column {
                SortColumn::Name => a
                    .display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase()),
                SortColumn::Publisher => a
                    .publisher
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&b.publisher.as_deref().unwrap_or("").to_ascii_lowercase()),
                SortColumn::Version => a.version.cmp(&b.version),
                SortColumn::Source => a.display_type_label().cmp(b.display_type_label()),
                SortColumn::Size => a.size_bytes.unwrap_or(0).cmp(&b.size_bytes.unwrap_or(0)),
                SortColumn::InstallDate => a.install_date.cmp(&b.install_date),
            };
            let ord = if ord == Ordering::Equal {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            } else {
                ord
            };
            if self.settings.sort_ascending {
                ord
            } else {
                ord.reverse()
            }
        });

        indices
    }

    fn selected_apps(&self, visible_ids: &[AppId]) -> Vec<AppEntry> {
        visible_ids.iter().filter(|id| self.selected_ids.contains(*id))
            .filter_map(|id| self.find_app(id).cloned()).collect()
    }

    fn confirm_remove_entries(&mut self, mut apps: Vec<AppEntry>) {
        apps.retain(|app| app.registry_hive.is_some() && app.registry_key_path.is_some());
        if !apps.is_empty() {
            self.wizard_rx = None;
            self.wizard = Some(WizardState {
                app_name: format!("Remove {} list entries", apps.len()),
                was_mutating: false,
                stage: WizardStage::ConfirmRemoveEntries(apps),
            });
        }
    }
}

fn render_drop_overlay(ctx: &egui::Context, palette: &Palette) {
    let screen = ctx.screen_rect();
    let body = egui::Rect::from_min_max(
        egui::Pos2::new(screen.left(), screen.top() + TITLEBAR_HEIGHT),
        screen.max,
    );
    egui::Area::new(egui::Id::new("drag_drop_target_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(body.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.allocate_exact_size(body.size(), egui::Sense::hover());
            let p = ui.painter();
            let scrim = egui::Color32::from_rgba_unmultiplied(
                palette.bg_canvas.r(),
                palette.bg_canvas.g(),
                palette.bg_canvas.b(),
                220,
            );
            p.rect_filled(body, egui::CornerRadius::ZERO, scrim);
            let card = egui::Rect::from_center_size(body.center(), egui::Vec2::new(370.0, 128.0));
            p.rect_filled(card, egui::CornerRadius::same(10), palette.bg_chrome);
            p.rect_stroke(
                card,
                egui::CornerRadius::same(10),
                egui::Stroke::new(1.5_f32, palette.accent),
                egui::StrokeKind::Inside,
            );
            crate::icons::paint_target_icon(
                p,
                egui::Pos2::new(card.center().x, card.top() + 34.0),
                palette.accent,
            );
            p.text(
                egui::Pos2::new(card.center().x, card.top() + 68.0),
                egui::Align2::CENTER_CENTER,
                tr("Drop to review removal", "Kaldırma işlemini incelemek için bırak"),
                egui::FontId::proportional(14.0),
                palette.text_primary,
            );
            p.text(
                egui::Pos2::new(card.center().x, card.top() + 92.0),
                egui::Align2::CENTER_CENTER,
                tr(
                    "Accepts .exe, .lnk shortcuts, or application folders",
                    ".exe, .lnk kısayolları veya uygulama klasörleri desteklenir",
                ),
                egui::FontId::proportional(11.5),
                palette.text_secondary,
            );
        });
}

fn recent_app_ids<'a>(previous: &[AppEntry], current: impl Iterator<Item = &'a AppEntry>) -> HashSet<AppId> {
    let previous: HashMap<_, _> = previous.iter().map(|app| (&app.id, app)).collect();
    current.filter(|app| previous.get(&app.id).is_none_or(|old|
        old.display_name != app.display_name || old.version != app.version || old.install_date != app.install_date
    )).map(|app| app.id.clone()).collect()
}

impl eframe::App for UninstallerApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::language::set_language(self.settings.language);
        if !self.win11_corners_applied {
            apply_win11_rounded_corners();
            self.win11_corners_applied = true;
        }
        if self.settings.minimize_to_tray {
            if self.tray.is_none() { self.tray = crate::tray::TrayIcon::register(); }
        } else if self.tray.is_some() {
            self.tray = None;
        }
        self.pump_background_messages(ctx);
        if ctx.input(|input| input.viewport().close_requested()) {
            if let Some(WizardState { stage: WizardStage::Deleting { stopping }, .. }) = self.wizard.as_mut() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_after_cleanup = true;
                self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
                *stopping = true;
            }
        }
        let theme = self.settings.effective_theme(ctx);
        let palette = apply_theme(ctx, theme);

        let list = match self.active_tab {
            ActiveTab::Desktop => &self.desktop_apps,
            ActiveTab::Store => &self.store_apps,
        };
        let filtered_indices = self.filtered_sorted_indices();
        let visible_ids: Vec<AppId> = filtered_indices
            .iter()
            .map(|&i| list[i].id.clone())
            .collect();

        let mut focus_search = false;
        let mut actions = Vec::new();
        let modal_open = self.wizard.is_some() || self.show_settings;
        let wants_keyboard_input = ctx.wants_keyboard_input();
        let mut is_dragging_files = false;

        ctx.input(|i| {
            if !modal_open {
                is_dragging_files = !i.raw.hovered_files.is_empty();
                match i.raw.dropped_files.as_slice() {
                    [egui::DroppedFile { path: Some(path), .. }] => {
                        actions.push(UiAction::UninstallTargetPath(path.clone()));
                    }
                    [] => {}
                    _ => {
                        self.status_notice = Some(tr(
                            "Drop one local target at a time.",
                            "Tek seferde bir yerel hedef bırakın.",
                        ).into());
                    }
                }
            }
            if !modal_open && i.modifiers.ctrl && i.key_pressed(egui::Key::Tab) {
                actions.push(UiAction::SwitchTab(match self.active_tab {
                    ActiveTab::Desktop => ActiveTab::Store,
                    ActiveTab::Store => ActiveTab::Desktop,
                }));
            }
            if i.modifiers.command && i.key_pressed(egui::Key::F) {
                focus_search = true;
            }
            if !modal_open && !wants_keyboard_input && !i.modifiers.ctrl && !i.modifiers.alt {
                for event in &i.events {
                    if let egui::Event::Text(text) = event {
                        if !text.chars().all(char::is_control) {
                            self.search_query.push_str(text);
                            focus_search = true;
                        }
                    }
                }
            }
            if i.modifiers.command && i.key_pressed(egui::Key::Comma) {
                self.show_settings = true;
            }
            if i.key_pressed(egui::Key::F1) {
                self.settings_tab = SettingsTab::About;
                self.show_settings = true;
            }
            if i.key_pressed(egui::Key::F5) && !self.is_loading_inventory {
                actions.push(UiAction::Refresh);
            }
            if i.key_pressed(egui::Key::Escape) {
                if self.show_settings {
                    self.show_settings = false;
                } else if !self.search_query.is_empty() {
                    self.search_query.clear();
                } else if self.selected_ids.len() > 1 {
                    actions.push(UiAction::ClearSelection);
                }
            }
            if !modal_open && !visible_ids.is_empty() {
                if i.key_pressed(egui::Key::ArrowDown) {
                    let cur_pos = self
                        .primary_selected_id()
                        .and_then(|sel| visible_ids.iter().position(|id| id == sel));
                    let next = cur_pos.map_or(0, |p| (p + 1).min(visible_ids.len() - 1));
                    actions.push(UiAction::SelectApp(visible_ids[next].clone()));
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    let cur_pos = self
                        .primary_selected_id()
                        .and_then(|sel| visible_ids.iter().position(|id| id == sel));
                    let prev = cur_pos.map_or(0, |p| p.saturating_sub(1));
                    actions.push(UiAction::SelectApp(visible_ids[prev].clone()));
                } else if (i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Enter))
                    && !wants_keyboard_input
                {
                    if self.selected_ids.len() >= 2 {
                        actions.push(UiAction::BatchUninstall { quiet: true });
                    } else if let Some(id) = self.primary_selected_id() {
                        actions.push(UiAction::Uninstall {
                            id: id.to_string(),
                            quiet: false,
                        });
                    }
                }
            }
        });

        // Custom theme-matched Windows 11-style titlebar
        egui::TopBottomPanel::top("custom_titlebar")
            .exact_height(TITLEBAR_HEIGHT)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_titlebar)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let app_icon = self.brand_textures.as_ref().map(|b| &b.app_icon);
                render_titlebar(ui, app_icon, self.tray.is_some(), &palette);
            });

        // Top compact toolbar
        egui::TopBottomPanel::top("toolbar")
            .exact_height(46.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_chrome)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| {
                let bar_actions = render_toolbar(
                    ui,
                    ToolbarProps {
                        brand_wordmark: self
                            .brand_textures
                            .as_ref()
                            .map(|b| (b.for_theme(self.settings.theme), b.aspect_ratio)),
                        active_tab: self.active_tab,
                        desktop_count: self.desktop_apps.len(),
                        store_count: self.store_apps.len(),
                        search_query: &mut self.search_query,
                        focus_search,
                        is_loading: self.is_loading_inventory,
                        is_elevated: self.is_elevated,
                        jev_active: self.settings.jev.is_ready(),
                        update_available: matches!(self.update_state, UpdateUiState::Available(_)),
                        theme_mode: theme,
                    },
                    &palette,
                );
                actions.extend(bar_actions);
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::Pos2::new(rect.left() - 12.0, rect.bottom() + 8.0),
                        egui::Pos2::new(rect.right() + 12.0, rect.bottom() + 8.0),
                    ],
                    egui::Stroke::new(1.0_f32, palette.border_hairline),
                );
            });

        let list = match self.active_tab {
            ActiveTab::Desktop => &self.desktop_apps,
            ActiveTab::Store => &self.store_apps,
        };
        let filtered_indices = self.filtered_sorted_indices();
        let filtered_refs: Vec<&AppEntry> = filtered_indices.iter().map(|&i| &list[i]).collect();
        let total_size_bytes: u64 = filtered_refs.iter().filter_map(|a| a.size_bytes).sum();
        let selected_app = self
            .primary_selected_id()
            .and_then(|id| list.iter().find(|a| a.id == id));

        // Bottom compact status / batch bar
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(25.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_chrome)
                    .inner_margin(egui::Margin::symmetric(10, 3)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::Pos2::new(rect.left() - 10.0, rect.top() - 3.0),
                        egui::Pos2::new(rect.right() + 10.0, rect.top() - 3.0),
                    ],
                    egui::Stroke::new(1.0_f32, palette.border_hairline),
                );
                let bar_actions = render_detail_bar(
                    ui,
                    StatusBarProps {
                        shown_count: filtered_refs.len(),
                        total_count: list.len(),
                        selected_count: self.selected_ids.len(),
                        total_size_bytes,
                        is_enriching: self.is_enriching || self.is_loading_inventory,
                        is_elevated: self.is_elevated,
                        selected_app,
                        status_notice: self.status_notice.as_deref(),
                    },
                    &palette,
                );
                actions.extend(bar_actions);
            });

        // Main table canvas
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_canvas)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                let table_actions = render_app_table(
                    ui,
                    AppTableProps {
                        apps: &filtered_refs,
                        selected_ids: &self.selected_ids,
                        sort_col: self.settings.sort_column,
                        sort_asc: self.settings.sort_ascending,
                        column_offsets: &self.settings.column_offsets,
                        recent_ids: &self.recent_ids,
                        icons: &self.icons,
                    },
                    &palette,
                );
                actions.extend(table_actions);
            });

        if !modal_open {
            self.handle_actions(actions, &visible_ids, ctx);
        }

        // Wizard modal
        if let Some(wizard) = &mut self.wizard {
            match render_wizard_modal(ctx, wizard, self.settings.auto_backup_registry, &palette) {
                WizardAction::Cancel => {
                    self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
                    let reload = wizard.was_mutating;
                    self.wizard = None;
                    self.wizard_rx = None;
                    if reload {
                        self.start_inventory_reload(ctx.clone());
                    }
                }
                WizardAction::SkipWait => {
                    self.wizard_skip_wait.store(true, AtomicOrdering::Relaxed);
                }
                WizardAction::KillBlockingProcesses => {
                    if let WizardStage::Review {
                        blocking_processes, ..
                    } = &mut wizard.stage
                    {
                        let pids: Vec<u32> = blocking_processes.iter().map(|p| p.pid).collect();
                        let killed = terminate_processes(&pids);
                        blocking_processes.clear();
                        self.status_notice =
                            Some(format!("Terminated {killed} locking process(es)."));
                    }
                }
                WizardAction::ConfirmDelete => {
                    self.execute_delete(ctx.clone());
                }
                WizardAction::StopDeleting => {
                    self.wizard_cancel.store(true, AtomicOrdering::Relaxed);
                    wizard.stage = WizardStage::Deleting { stopping: true };
                }
                action @ (WizardAction::ForceAfterFailure | WizardAction::ScanSuccessful) => {
                    if let WizardStage::UninstallFailed { succeeded, failed, .. } = &wizard.stage {
                        let mut apps = succeeded.clone();
                        if action == WizardAction::ForceAfterFailure { apps.extend(failed.iter().cloned()); }
                        self.launch_wizard_flow(apps, false, false, false, false, ctx.clone());
                    }
                }
                WizardAction::ConfirmTarget => {
                    if let WizardStage::ConfirmTarget(app, _) = &wizard.stage {
                        let app = app.as_ref().clone();
                        self.launch_wizard_flow(vec![app], true, false, false, false, ctx.clone());
                    }
                }
                WizardAction::ConfirmRemoveEntries => {
                    if let WizardStage::ConfirmRemoveEntries(apps) = &wizard.stage {
                        let apps = apps.clone();
                        wizard.was_mutating = true;
                        wizard.stage = WizardStage::Deleting { stopping: false };
                        let (tx, rx) = unbounded();
                        self.wizard_rx = Some(rx);
                        self.wizard_cancel = Arc::new(AtomicBool::new(false));
                        let backup = self.settings.auto_backup_registry;
                        let cancel = self.wizard_cancel.clone();
                        let ctx = ctx.clone();
                        std::thread::spawn(move || {
                            let report = remove_uninstall_entries(&apps, backup, &cancel);
                            let _ = tx.send(WizardMsg::DeleteFinished(report));
                            ctx.request_repaint();
                        });
                    }
                }
                WizardAction::ExportLeftovers => {
                    if let WizardStage::Review { items, .. } = &wizard.stage {
                        if let Some(path) = pick_html_report_file("leftover_scan.html") {
                            self.status_notice = Some(match export_leftovers_html(&wizard.app_name, items, &path) {
                                Ok(()) => format!("Exported to {}", path.display()),
                                Err(error) => error.to_string(),
                            });
                        }
                    }
                }
                WizardAction::Close => {
                    let reload = wizard.was_mutating;
                    self.wizard = None;
                    self.wizard_rx = None;
                    if reload {
                        self.start_inventory_reload(ctx.clone());
                    }
                }
                WizardAction::None => {}
            }
        }

        // Settings, Updates & About modal
        if self.show_settings {
            let brand_wordmark = self
                .brand_textures
                .as_ref()
                .map(|b| (b.for_theme(theme), b.aspect_ratio));
            match render_settings_modal(
                ctx,
                SettingsModalProps {
                    active_tab: &mut self.settings_tab,
                    settings: &mut self.settings,
                    backups: &self.backups,
                    channel: self.distribution_channel,
                    update_state: &self.update_state,
                    brand_wordmark,
                },
                &palette,
            ) {
                SettingsAction::ReloadInventory => {
                    self.start_inventory_reload(ctx.clone());
                }
                SettingsAction::ClearCache => {
                    let _ = InventoryCache::clear();
                    self.cache = InventoryCache::default();
                    self.status_notice = Some("Cache cleared.".into());
                    self.start_inventory_reload(ctx.clone());
                }
                SettingsAction::OpenBackupsFolder => {
                    let dir = backups_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = open_in_explorer(&dir);
                }
                SettingsAction::RestoreBackup(path) => match restore_backup(&path) {
                    Ok(()) => {
                        self.status_notice = Some(format!(
                            "Restored registry backup {}",
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("backup.reg")
                        ));
                        self.start_inventory_reload(ctx.clone());
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Restore failed: {e}"));
                    }
                },
                SettingsAction::CheckForUpdates => {
                    self.start_update_check(ctx.clone());
                }
                SettingsAction::InstallUpdate(release) => {
                    self.start_update_install(release, ctx.clone());
                }
                SettingsAction::OpenUrl(url) => {
                    let _ = open_url(&url);
                }
                SettingsAction::Close => {
                    self.show_settings = false;
                }
                SettingsAction::None => {}
            }
        }

        if is_dragging_files && !modal_open {
            render_drop_overlay(ctx, &palette);
        }

        paint_frame_and_handle_resize(ctx, &palette);

        if self.is_enriching
            || self.is_loading_inventory
            || self.wizard.is_some()
            || matches!(
                self.update_state,
                UpdateUiState::Checking | UpdateUiState::Installing
            )
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}

fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
