pub mod app_table;
pub mod detail_bar;
pub mod settings_modal;
pub mod titlebar;
pub mod toolbar;
pub mod wizard_modal;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveTab {
    Desktop,
    Store,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortColumn {
    #[default]
    Name,
    Publisher,
    Version,
    Source,
    Size,
    InstallDate,
}

/// User-initiated actions emitted by UI views and handled centrally in `app.rs`.
#[derive(Debug, Clone)]
pub enum UiAction {
    SwitchTab(ActiveTab),
    Refresh,
    MonitorInstall,
    PickTargetFile,
    PickTargetFolder,
    UninstallTargetPath(std::path::PathBuf),
    ExportHtml,
    OpenSettings,
    ToggleTheme,
    RelaunchAdmin,
    ToggleSort(SortColumn),
    ResetColumns,
    ResizeColumn { index: usize, delta: f32 },
    SelectApp(String),
    ToggleMultiSelect(String),
    RangeSelect(String),
    ClearSelection,
    BatchUninstall { quiet: bool },
    BatchForceRemove,
    BatchRemoveEntries,
    Uninstall { id: String, quiet: bool },
    UninstallViaPkgMgr { id: String },
    Modify { id: String },
    ForceRemove { id: String },
    RemoveEntryOnly { id: String },
    ScanLeftoversOnly { id: String },
    JumpToRegistry { id: String },
    OpenInstallFolder { id: String },
    OpenUninstallSource { id: String },
    OpenStoreListing { id: String },
    OpenWebsite { id: String },
    GoogleSearch { id: String },
    CopyDetails { id: String },
}
