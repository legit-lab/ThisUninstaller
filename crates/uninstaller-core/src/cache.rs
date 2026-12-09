use crate::error::CoreResult;
use crate::model::{AppEntry, AppId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};

const CACHE_VERSION: u32 = 2;

/// Cached per-application facts persisted across launches (modeled after `CUninstallCache`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedAppMetrics {
    pub size_bytes: Option<u64>,
    pub size_verified: bool,
    pub resolved_location: Option<PathBuf>,
    pub resolved_icon_path: Option<String>,
    pub icon_unavailable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventoryCache {
    pub version: u32,
    pub desktop_apps: Vec<AppEntry>,
    pub store_apps: Vec<AppEntry>,
    pub metrics: HashMap<AppId, CachedAppMetrics>,
}

impl Default for InventoryCache {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            desktop_apps: Vec::new(),
            store_apps: Vec::new(),
            metrics: HashMap::new(),
        }
    }
}

impl InventoryCache {
    /// Returns `%LOCALAPPDATA%\thisuninstaller\cache.v1.json`.
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("thisuninstaller").join("cache.v1.json")
    }

    /// Loads cache if present and version-compatible; returns empty cache on mismatch.
    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &PathBuf) -> Self {
        let Ok(raw) = fs::read(path) else {
            return Self::default();
        };
        match serde_json::from_slice::<Self>(&raw) {
            Ok(cache) if cache.version == CACHE_VERSION => cache,
            _ => Self::default(),
        }
    }

    /// Atomically writes the cache via a temporary sibling file.
    pub fn save(&self) -> CoreResult<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &PathBuf) -> CoreResult<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(self)?;
        fs::write(&tmp, bytes)?;
        let tmp_w = crate::shell::to_wide(&tmp);
        let destination = crate::shell::to_wide(path);
        unsafe {
            MoveFileExW(
                PCWSTR(tmp_w.as_ptr()), PCWSTR(destination.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )?;
        }
        Ok(())
    }

    /// Removes the cache file on disk.
    pub fn clear() -> CoreResult<()> {
        let path = Self::default_path();
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Applies previously verified sizes & resolved install paths to freshly loaded entries.
    pub fn hydrate(&self, apps: &mut [AppEntry]) {
        for app in apps {
            if app.is_browser_pwa() {
                app.install_location = None;
                app.size_bytes = None;
                app.size_verified = false;
                continue;
            }
            if let Some(m) = self.metrics.get(&app.id) {
                if m.size_verified && m.size_bytes.is_some() {
                    app.size_bytes = m.size_bytes;
                    app.size_verified = true;
                }
                if app.install_location.is_none() && m.resolved_location.is_some() {
                    app.install_location = m.resolved_location.clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_cache_atomic_save() {
        let dir = std::env::temp_dir().join(format!("thisuninstaller_cache_test_{}", std::process::id()));
        let path = dir.join("cache.v1.json");
        let mut cache = InventoryCache::default();
        cache.metrics.insert(
            "test-app".into(),
            CachedAppMetrics {
                size_bytes: Some(42_000),
                size_verified: true,
                resolved_location: Some(PathBuf::from(r"C:\Program Files\TestApp")),
                resolved_icon_path: None,
                icon_unavailable: false,
            },
        );
        cache.save_to(&path).expect("save cache");
        let loaded = InventoryCache::load_from(&path);
        assert_eq!(loaded.version, CACHE_VERSION);
        assert_eq!(loaded.metrics.get("test-app").unwrap().size_bytes, Some(42_000));
        let _ = fs::remove_dir_all(dir);
    }
}
