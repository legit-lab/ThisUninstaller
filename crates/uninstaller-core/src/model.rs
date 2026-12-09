use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Stable identifier for an installed application entry.
pub type AppId = String;

/// Registry root hive for Win32 uninstall records and leftover items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegistryHive {
    Hklm,
    Hkcu,
}

impl RegistryHive {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hklm => "HKEY_LOCAL_MACHINE",
            Self::Hkcu => "HKEY_CURRENT_USER",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::Hklm => "HKLM",
            Self::Hkcu => "HKCU",
        }
    }
}

/// Registry WOW64 view from which a Win32 entry was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegistryView {
    Native64,
    Wow6432,
    User,
}

/// Package manager that owns or installed an application, when detected.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PkgManager {
    Winget(String),
    Scoop(String),
    Chocolatey(String),
}

impl PkgManager {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Winget(_) => "Winget",
            Self::Scoop(_) => "Scoop",
            Self::Chocolatey(_) => "Choco",
        }
    }

    pub fn package_id(&self) -> &str {
        match self {
            Self::Winget(id) | Self::Scoop(id) | Self::Chocolatey(id) => id,
        }
    }
}

/// Origin / installer classification of an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AppSource {
    DesktopWin32,
    DesktopMsi,
    StoreUwp,
}

impl AppSource {
    pub fn is_desktop(self) -> bool {
        matches!(self, Self::DesktopWin32 | Self::DesktopMsi)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DesktopWin32 => "Win32",
            Self::DesktopMsi => "MSI",
            Self::StoreUwp => "Store",
        }
    }
}

/// Metadata describing an installed desktop or Microsoft Store application.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: AppId,
    pub display_name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    /// Normalized `YYYY-MM-DD` install date when available.
    pub install_date: Option<String>,
    /// Disk size in bytes (from registry `EstimatedSize` or background folder walk).
    pub size_bytes: Option<u64>,
    /// True once `size_bytes` has been accurately computed by the folder sizer.
    pub size_verified: bool,
    pub install_location: Option<PathBuf>,
    pub display_icon: Option<String>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub modify_path: Option<String>,
    pub url_info_about: Option<String>,
    pub source: AppSource,
    pub is_system_component: bool,
    pub registry_hive: Option<RegistryHive>,
    pub registry_view: Option<RegistryView>,
    pub registry_key_path: Option<String>,
    /// MSI product GUID (`{XXXXXXXX-...}`) when `source == AppSource::DesktopMsi`.
    pub msi_product_code: Option<String>,
    /// Store package full name when `source == AppSource::StoreUwp`.
    pub package_full_name: Option<String>,
    /// Store package family name when `source == AppSource::StoreUwp`.
    pub package_family_name: Option<String>,
    /// Detected package manager ownership (Winget / Scoop / Chocolatey).
    #[serde(default)]
    pub pkg_manager: Option<PkgManager>,
    /// True if this app has a saved Install Monitor trace (`TracedInstallLog`).
    #[serde(default)]
    pub is_traced: bool,
}

impl AppEntry {
    /// Full human-readable registry path (e.g. `HKEY_LOCAL_MACHINE\SOFTWARE\...`).
    pub fn full_registry_path(&self) -> Option<String> {
        let hive = self.registry_hive?;
        let subkey = self.registry_key_path.as_deref()?;
        Some(format!("{}\\{}", hive.as_str(), subkey))
    }

    /// Returns `true` for Chromium/Brave/Edge installed web apps (PWAs) whose
    /// uninstall command invokes the host browser with `--uninstall-app-id=`.
    pub fn is_browser_pwa(&self) -> bool {
        self.uninstall_string
            .as_deref()
            .is_some_and(|u| u.to_ascii_lowercase().contains("--uninstall-app-id="))
    }

    pub fn display_type_label(&self) -> &'static str {
        if self.is_browser_pwa() {
            "Web"
        } else {
            self.source.label()
        }
    }
}

/// Kind of leftover trace found after an uninstall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LeftoverKind {
    Directory,
    File,
    Shortcut,
    RegistryKey,
    RegistryValue,
    ScheduledTask,
}

impl LeftoverKind {
    pub fn is_filesystem(self) -> bool {
        matches!(self, Self::Directory | Self::File | Self::Shortcut)
    }

    pub fn is_registry(self) -> bool {
        matches!(self, Self::RegistryKey | Self::RegistryValue)
    }

    pub fn is_task(self) -> bool {
        matches!(self, Self::ScheduledTask)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "Folder",
            Self::File => "File",
            Self::Shortcut => "Shortcut",
            Self::RegistryKey => "Reg Key",
            Self::RegistryValue => "Reg Value",
            Self::ScheduledTask => "Task",
        }
    }
}

/// Safety classification for a discovered leftover item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RiskLevel {
    Safe,
    SharedComponent,
    Uncertain,
    SystemCritical,
}

impl RiskLevel {
    /// Whether this risk tier should be checked by default in the cleanup wizard.
    pub fn default_selected(self) -> bool {
        matches!(self, Self::Safe)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Safe => "Safe",
            Self::SharedComponent => "Shared",
            Self::Uncertain => "Review",
            Self::SystemCritical => "Protected",
        }
    }
}

/// Optional calibrated decision attached by a local heuristic or Jev adjudicator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdjudicationInfo {
    pub provider: String,
    pub belongs_probability: f32,
    pub risk: RiskLevel,
    pub note: String,
}

/// A single leftover filesystem or registry artifact queued for user review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeftoverItem {
    pub id: u64,
    pub kind: LeftoverKind,
    /// Display path (filesystem path or `HKLM\...` / `HKCU\...`).
    pub display_path: String,
    pub fs_path: Option<PathBuf>,
    pub reg_hive: Option<RegistryHive>,
    pub reg_subkey: Option<String>,
    pub reg_value_name: Option<String>,
    /// Task Scheduler path (e.g. `\MyApp\AutoUpdate`) when `kind == ScheduledTask`.
    #[serde(default)]
    pub task_name: Option<String>,
    pub size_bytes: Option<u64>,
    pub reason: String,
    pub risk: RiskLevel,
    pub selected: bool,
    pub adjudication: Option<AdjudicationInfo>,
}

/// Outcome of deleting user-selected leftovers.
#[derive(Debug, Default, Clone)]
pub struct CleanupReport {
    pub removed_count: usize,
    pub scheduled_on_reboot_count: usize,
    pub backup_reg_path: Option<PathBuf>,
    pub failed_items: Vec<(String, String)>,
    pub cancelled: bool,
}

/// Decoded RGBA icon bitmap ready for GPU texture upload.
#[derive(Debug, Clone)]
pub struct IconRgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Format byte sizes in compact human-readable form (e.g. `142.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
