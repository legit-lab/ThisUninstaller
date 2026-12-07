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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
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
    ExportHtml,
    OpenSettings,
    ToggleTheme,
    RelaunchAdmin,
    ToggleSort(SortColumn),
    SelectApp(String),
    ToggleMultiSelect(String),
    RangeSelect(String),
    ClearSelection,
    BatchUninstall { quiet: bool },
    Uninstall { id: String, quiet: bool },
    UninstallViaPkgMgr { id: String },
    Modify { id: String },
    ForceRemove { id: String },
    RemoveEntryOnly { id: String },
    ScanLeftoversOnly { id: String },
    JumpToRegistry { id: String },
    OpenInstallFolder { id: String },
    OpenWebsite { id: String },
    GoogleSearch { id: String },
    CopyDetails { id: String },
}
