pub mod icon;
pub mod size;

use crate::inventory::location::resolve_install_location;
use crate::model::{AppEntry, AppId, IconRgba};
use crossbeam_channel::Sender;
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Incremental updates pushed from background enrichment threads to the UI.
#[derive(Debug, Clone)]
pub enum EnrichmentEvent {
    LocationResolved { id: AppId, path: PathBuf },
    SizeComputed { id: AppId, size_bytes: u64 },
    IconLoaded { id: AppId, icon: IconRgba },
    Finished,
}

/// Runs asynchronous location resolution, accurate folder sizing, and icon extraction
/// across a Rayon thread pool without blocking the UI thread.
pub fn spawn_enrichment(
    apps: Vec<AppEntry>,
    tx: Sender<EnrichmentEvent>,
    cancel: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("inventory-enrich".into())
        .spawn(move || {
            // Phase 1: Resolve icons & locations quickly in parallel so the table looks crisp immediately.
            apps.par_iter().for_each(|app| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let mut resolved_app = app.clone();
                if resolved_app.install_location.is_none() {
                    if let Some(loc) = resolve_install_location(&resolved_app) {
                        resolved_app.install_location = Some(loc.clone());
                        let _ = tx.send(EnrichmentEvent::LocationResolved {
                            id: app.id.clone(),
                            path: loc,
                        });
                    }
                }
                if let Some(icon) = icon::extract_app_icon(&resolved_app) {
                    let _ = tx.send(EnrichmentEvent::IconLoaded {
                        id: app.id.clone(),
                        icon,
                    });
                }
                if !resolved_app.size_verified {
                    if let Some(loc) = &resolved_app.install_location {
                        if let Some(bytes) = size::calculate_dir_size(loc, &cancel) {
                            if bytes > 0 {
                                let _ = tx.send(EnrichmentEvent::SizeComputed {
                                    id: app.id.clone(),
                                    size_bytes: bytes,
                                });
                            }
                        }
                    }
                }
            });

            let _ = tx.send(EnrichmentEvent::Finished);
        })
        .ok();
}
