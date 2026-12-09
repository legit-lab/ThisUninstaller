use std::path::PathBuf;
use thiserror::Error;

/// Unified error type for `uninstaller-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Windows API error: {0}")]
    Win32(#[from] windows::core::Error),

    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("Registry key error ({path}): {message}")]
    Registry { path: String, message: String },

    #[error("Uninstall command is missing or empty for '{0}'")]
    MissingUninstallCommand(String),

    #[error("Failed to launch process '{command}': {reason}")]
    ProcessLaunch { command: String, reason: String },

    #[error("Process '{command}' exited with status {code} (0x{code:08X})")]
    ProcessExit { command: String, code: u32 },

    #[error("Path is protected and cannot be deleted: {0}")]
    ProtectedPath(PathBuf),

    #[error("Adjudicator request failed: {0}")]
    Adjudicator(String),

    #[error("{0}")]
    Update(String),

    #[error("Operation cancelled")]
    Cancelled,
}

pub type CoreResult<T> = Result<T, CoreError>;
