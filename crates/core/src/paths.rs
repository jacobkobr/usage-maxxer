//! Filesystem locations. Everything the application writes lives under one
//! per-user directory so that "delete local data" is complete.

use crate::brand;
use std::path::{Path, PathBuf};

/// Overrides the data directory (used by tests and portable setups).
pub const DATA_DIR_ENV: &str = "USAGE_MAXXER_DATA_DIR";

pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join(brand::DATA_DIR_NAME)
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_location() -> Self {
        Self::new(data_dir())
    }

    pub fn database(&self, simulated: bool) -> PathBuf {
        self.root.join(if simulated {
            "simulation.sqlite3"
        } else {
            "usage-maxxer.sqlite3"
        })
    }

    /// Per-session observation files written by the status line helper.
    pub fn claude_spool(&self) -> PathBuf {
        self.root.join("claude").join("sessions")
    }

    /// The user's original status line, chained by the helper.
    pub fn claude_chain_file(&self) -> PathBuf {
        self.root.join("claude").join("statusline-chain.json")
    }

    pub fn claude_backups(&self) -> PathBuf {
        self.root.join("claude").join("backups")
    }

    pub fn reports(&self) -> PathBuf {
        self.root.join("reports")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
}

/// Write a file atomically: write to a sibling temp file, then rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "tmp{}",
        std::process::id()
            ^ (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0))
    ));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}
