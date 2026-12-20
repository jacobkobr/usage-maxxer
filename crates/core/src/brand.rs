//! Centralized branding. Renaming the application means changing these
//! constants plus the handful of non-Rust locations listed in
//! `docs/development.md` ("Renaming the application").

/// Human-readable product name.
pub const APP_NAME: &str = "usage-maxxer";
/// Directory name used under the OS local data directory.
pub const DATA_DIR_NAME: &str = "usage-maxxer";
/// Name sent as `clientInfo.name` to the Codex App Server.
pub const CODEX_CLIENT_NAME: &str = "usage_maxxer";
/// Subcommand the main binary accepts to act as the Claude Code status line helper.
pub const STATUSLINE_SUBCOMMAND: &str = "statusline";
/// Marker written into Claude Code settings so our own entry can be recognized.
pub const STATUSLINE_MARKER: &str = "usage-maxxer";
/// Application version (from Cargo).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
