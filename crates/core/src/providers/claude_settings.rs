//! Non-destructive installation of the status line helper into Claude Code's
//! user settings (`~/.claude/settings.json`, or `$CLAUDE_CONFIG_DIR`).
//!
//! Rules:
//! * Nothing is written without an explicit `apply` that echoes the hash of
//!   the file the user previewed. If the file changed since, apply refuses.
//! * Before writing, the complete settings file is copied to a timestamped
//!   backup in our data directory.
//! * Only the `statusLine` key is changed; every other key and the key order
//!   are preserved. The user's original `statusLine` object is saved and the
//!   helper chains to it.
//! * Removal restores the original `statusLine` object (or removes the key if
//!   there was none) only if the current value is still ours.

use crate::brand;
use crate::paths::{write_atomic, AppPaths};
use crate::providers::claude_statusline::{read_chain, ChainConfig};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub fn claude_config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d));
    }
    dirs::home_dir().map(|h| h.join(".claude"))
}

pub fn user_settings_path() -> Option<PathBuf> {
    claude_config_dir().map(|d| d.join("settings.json"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationState {
    /// Our helper is configured as the status line.
    Installed,
    /// Not configured.
    NotInstalled,
    /// We installed it, but the status line has since been changed by
    /// someone else; we leave it alone.
    Replaced,
    /// The settings file exists but is not valid JSON; we refuse to touch it.
    SettingsUnreadable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationStatus {
    pub state: IntegrationState,
    pub settings_path: Option<String>,
    pub current_status_line: Option<Value>,
    pub chained_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPreview {
    pub settings_path: String,
    pub settings_exists: bool,
    /// Hash of the file as previewed; must be echoed to `apply_install`.
    pub settings_hash: String,
    pub current_status_line: Option<Value>,
    pub new_status_line: Value,
    /// The existing command that will keep running through the helper.
    pub chained_command: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not locate the Claude Code configuration directory")]
    NoConfigDir,
    #[error("Claude Code settings at {0} are not valid JSON; refusing to modify them: {1}")]
    Invalid(String, String),
    #[error("settings changed since the preview was generated; review the new preview")]
    ChangedSincePreview,
    #[error("the status line is already managed by {}", brand::APP_NAME)]
    AlreadyInstalled,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn is_our_status_line(v: &Value) -> bool {
    v.get("command")
        .and_then(Value::as_str)
        .map(|c| {
            c.contains(brand::STATUSLINE_MARKER)
                && c.trim_end().ends_with(brand::STATUSLINE_SUBCOMMAND)
        })
        .unwrap_or(false)
}

/// Build the shell command Claude Code will run. Claude Code runs status
/// line commands through Git Bash on Windows when installed, otherwise
/// PowerShell; elsewhere through a POSIX shell. A bare forward-slash path
/// without spaces works in all of them, so we prefer that and fall back to a
/// shell-appropriate quoted form.
pub fn helper_command(exe: &Path) -> String {
    let raw = exe.to_string_lossy().replace('\\', "/");
    let sub = brand::STATUSLINE_SUBCOMMAND;
    if !raw.contains(' ') {
        return format!("{raw} {sub}");
    }
    #[cfg(windows)]
    {
        if let Some(short) = crate::providers::discovery::short_path(exe) {
            let s = short.to_string_lossy().replace('\\', "/");
            if !s.contains(' ') {
                return format!("{s} {sub}");
            }
        }
        if crate::providers::discovery::git_bash().is_none() {
            return format!("& \"{raw}\" {sub}");
        }
    }
    format!("\"{raw}\" {sub}")
}

fn hash_bytes(b: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for x in b {
        h ^= u64::from(*x);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}-{}", b.len())
}

/// Raw file bytes (if the file exists) and the parsed top-level object.
type ReadSettings = (Option<Vec<u8>>, Map<String, Value>);

fn read_settings(path: &Path) -> Result<ReadSettings, SettingsError> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let trimmed = text.trim_start_matches('\u{feff}').trim();
            if trimmed.is_empty() {
                return Ok((Some(bytes), Map::new()));
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(Value::Object(m)) => Ok((Some(bytes), m)),
                Ok(_) => Err(SettingsError::Invalid(
                    path.display().to_string(),
                    "top level is not an object".into(),
                )),
                Err(e) => Err(SettingsError::Invalid(
                    path.display().to_string(),
                    e.to_string(),
                )),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((None, Map::new())),
        Err(e) => Err(e.into()),
    }
}

pub fn status(paths: &AppPaths, settings_path: Option<&Path>) -> IntegrationStatus {
    let Some(sp) = settings_path
        .map(Path::to_path_buf)
        .or_else(user_settings_path)
    else {
        return IntegrationStatus {
            state: IntegrationState::NotInstalled,
            settings_path: None,
            current_status_line: None,
            chained_command: None,
        };
    };
    let chain = read_chain(paths);
    let chained_command = chain
        .as_ref()
        .and_then(|c| c.original_command().map(str::to_owned));
    match read_settings(&sp) {
        Err(_) => IntegrationStatus {
            state: IntegrationState::SettingsUnreadable,
            settings_path: Some(sp.display().to_string()),
            current_status_line: None,
            chained_command,
        },
        Ok((_, map)) => {
            let current = map.get("statusLine").cloned();
            let state = match (&current, &chain) {
                (Some(v), _) if is_our_status_line(v) => IntegrationState::Installed,
                (_, Some(_)) => IntegrationState::Replaced,
                _ => IntegrationState::NotInstalled,
            };
            IntegrationStatus {
                state,
                settings_path: Some(sp.display().to_string()),
                current_status_line: current,
                chained_command,
            }
        }
    }
}

pub fn preview_install(
    exe: &Path,
    settings_path: Option<&Path>,
) -> Result<InstallPreview, SettingsError> {
    let sp = settings_path
        .map(Path::to_path_buf)
        .or_else(user_settings_path)
        .ok_or(SettingsError::NoConfigDir)?;
    let (bytes, map) = read_settings(&sp)?;
    let current = map.get("statusLine").cloned();
    if current.as_ref().is_some_and(is_our_status_line) {
        return Err(SettingsError::AlreadyInstalled);
    }
    let mut new_line = match &current {
        Some(Value::Object(o)) => o.clone(),
        _ => Map::new(),
    };
    new_line.insert("type".into(), Value::String("command".into()));
    new_line.insert("command".into(), Value::String(helper_command(exe)));
    let chained = current
        .as_ref()
        .filter(|v| v.get("type").and_then(Value::as_str) == Some("command"))
        .and_then(|v| v.get("command").and_then(Value::as_str))
        .map(str::to_owned);
    let mut notes = vec![
        "Only the \"statusLine\" setting changes; all other settings are preserved.".to_owned(),
        "A full backup of settings.json is saved before writing.".to_owned(),
        "Project-level .claude/settings.json files that define their own statusLine take precedence in those projects."
            .to_owned(),
    ];
    if chained.is_some() {
        notes.push(
            "Your current status line keeps working: the helper runs it and shows its output."
                .into(),
        );
    } else {
        notes.push(
            "You have no status line today; the helper will show a compact usage summary.".into(),
        );
    }
    if current
        .as_ref()
        .is_some_and(|v| v.get("type").and_then(Value::as_str) != Some("command"))
    {
        notes.push("Your current statusLine is not a command type and cannot be chained; it will be restored on removal.".into());
    }
    Ok(InstallPreview {
        settings_path: sp.display().to_string(),
        settings_exists: bytes.is_some(),
        settings_hash: bytes
            .as_deref()
            .map(hash_bytes)
            .unwrap_or_else(|| "absent".into()),
        current_status_line: current,
        new_status_line: Value::Object(new_line),
        chained_command: chained,
        notes,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub settings_path: String,
    pub backup_path: Option<String>,
}

pub fn apply_install(
    paths: &AppPaths,
    preview: &InstallPreview,
    now: DateTime<Utc>,
) -> Result<ApplyResult, SettingsError> {
    let sp = PathBuf::from(&preview.settings_path);
    let (bytes, mut map) = read_settings(&sp)?;
    let hash = bytes
        .as_deref()
        .map(hash_bytes)
        .unwrap_or_else(|| "absent".into());
    if hash != preview.settings_hash {
        return Err(SettingsError::ChangedSincePreview);
    }
    let backup_path = match &bytes {
        Some(b) => {
            let bp = paths
                .claude_backups()
                .join(format!("settings-{}.json", now.format("%Y%m%dT%H%M%SZ")));
            write_atomic(&bp, b)?;
            Some(bp.display().to_string())
        }
        None => None,
    };
    let chain = ChainConfig {
        original: preview.current_status_line.clone(),
        installed_at: now,
        settings_path: preview.settings_path.clone(),
    };
    write_atomic(
        &paths.claude_chain_file(),
        &serde_json::to_vec_pretty(&chain).map_err(std::io::Error::other)?,
    )?;
    map.insert("statusLine".into(), preview.new_status_line.clone());
    write_settings(&sp, &map)?;
    Ok(ApplyResult {
        settings_path: preview.settings_path.clone(),
        backup_path,
    })
}

fn write_settings(path: &Path, map: &Map<String, Value>) -> std::io::Result<()> {
    let mut text =
        serde_json::to_string_pretty(&Value::Object(map.clone())).map_err(std::io::Error::other)?;
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveResult {
    /// True if settings.json was modified.
    pub settings_changed: bool,
    pub restored: Option<Value>,
    pub message: String,
}

pub fn remove_install(
    paths: &AppPaths,
    settings_path: Option<&Path>,
) -> Result<RemoveResult, SettingsError> {
    let chain = read_chain(paths);
    let sp = settings_path
        .map(Path::to_path_buf)
        .or_else(|| chain.as_ref().map(|c| PathBuf::from(&c.settings_path)))
        .or_else(user_settings_path)
        .ok_or(SettingsError::NoConfigDir)?;
    let (_, mut map) = read_settings(&sp)?;
    let current = map.get("statusLine").cloned();
    let result = if current.as_ref().is_some_and(is_our_status_line) {
        let original = chain.as_ref().and_then(|c| c.original.clone());
        match &original {
            Some(v) => {
                map.insert("statusLine".into(), v.clone());
            }
            None => {
                map.remove("statusLine");
            }
        }
        write_settings(&sp, &map)?;
        RemoveResult {
            settings_changed: true,
            message: if original.is_some() {
                "Restored your original status line.".into()
            } else {
                "Removed the status line helper.".into()
            },
            restored: original,
        }
    } else {
        RemoveResult {
            settings_changed: false,
            restored: None,
            message: "The status line is not managed by this app; settings were left unchanged."
                .into(),
        }
    };
    let _ = std::fs::remove_file(paths.claude_chain_file());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap()
    }

    fn exe() -> PathBuf {
        PathBuf::from("C:/Users/dev/AppData/Local/usage-maxxer/usage-maxxer.exe")
    }

    #[test]
    fn preserves_existing_settings_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let sp = dir.path().join("settings.json");
        let original = r#"{
  "model": "opus",
  "permissions": { "allow": ["Bash(git status)"] },
  "statusLine": { "type": "command", "command": "~/.claude/statusline.sh", "padding": 2 },
  "zLast": true
}"#;
        std::fs::write(&sp, original).unwrap();

        let preview = preview_install(&exe(), Some(&sp)).unwrap();
        assert_eq!(
            preview.chained_command.as_deref(),
            Some("~/.claude/statusline.sh")
        );
        assert_eq!(preview.new_status_line["padding"], 2, "padding preserved");
        assert!(is_our_status_line(&preview.new_status_line));

        // Nothing written by preview.
        assert_eq!(std::fs::read_to_string(&sp).unwrap(), original);

        let res = apply_install(&paths, &preview, now()).unwrap();
        let backup = std::fs::read_to_string(res.backup_path.unwrap()).unwrap();
        assert_eq!(backup, original, "backup is an exact copy");

        let after: Value = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert_eq!(after["model"], "opus");
        assert_eq!(after["permissions"]["allow"][0], "Bash(git status)");
        assert!(is_our_status_line(&after["statusLine"]));
        let keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            vec!["model", "permissions", "statusLine", "zLast"],
            "key order preserved"
        );

        assert_eq!(status(&paths, Some(&sp)).state, IntegrationState::Installed);
        assert_eq!(
            read_chain(&paths).unwrap().original_command(),
            Some("~/.claude/statusline.sh")
        );

        let removed = remove_install(&paths, Some(&sp)).unwrap();
        assert!(removed.settings_changed);
        let restored: Value = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert_eq!(restored["statusLine"]["command"], "~/.claude/statusline.sh");
        assert_eq!(restored["statusLine"]["padding"], 2);
        assert_eq!(
            status(&paths, Some(&sp)).state,
            IntegrationState::NotInstalled
        );
    }

    #[test]
    fn install_without_existing_file_and_remove_deletes_key() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let sp = dir.path().join("cfg").join("settings.json");
        let preview = preview_install(&exe(), Some(&sp)).unwrap();
        assert!(!preview.settings_exists);
        let res = apply_install(&paths, &preview, now()).unwrap();
        assert!(res.backup_path.is_none());
        remove_install(&paths, Some(&sp)).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert!(v.get("statusLine").is_none());
    }

    #[test]
    fn refuses_when_changed_since_preview() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let sp = dir.path().join("settings.json");
        std::fs::write(&sp, "{}").unwrap();
        let preview = preview_install(&exe(), Some(&sp)).unwrap();
        std::fs::write(&sp, r#"{"model":"sonnet"}"#).unwrap();
        assert!(matches!(
            apply_install(&paths, &preview, now()),
            Err(SettingsError::ChangedSincePreview)
        ));
    }

    #[test]
    fn refuses_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let sp = dir.path().join("settings.json");
        std::fs::write(&sp, "{ // comment\n }").unwrap();
        assert!(matches!(
            preview_install(&exe(), Some(&sp)),
            Err(SettingsError::Invalid(..))
        ));
    }

    #[test]
    fn does_not_clobber_user_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let sp = dir.path().join("settings.json");
        std::fs::write(&sp, "{}").unwrap();
        let preview = preview_install(&exe(), Some(&sp)).unwrap();
        apply_install(&paths, &preview, now()).unwrap();
        std::fs::write(
            &sp,
            r#"{"statusLine":{"type":"command","command":"my-own"}}"#,
        )
        .unwrap();
        assert_eq!(status(&paths, Some(&sp)).state, IntegrationState::Replaced);
        let r = remove_install(&paths, Some(&sp)).unwrap();
        assert!(!r.settings_changed);
        assert!(std::fs::read_to_string(&sp).unwrap().contains("my-own"));
    }

    #[test]
    fn already_installed_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let sp = dir.path().join("settings.json");
        let p = preview_install(&exe(), Some(&sp)).unwrap();
        apply_install(&paths, &p, now()).unwrap();
        assert!(matches!(
            preview_install(&exe(), Some(&sp)),
            Err(SettingsError::AlreadyInstalled)
        ));
    }

    #[test]
    fn helper_command_uses_forward_slashes() {
        let c = helper_command(&PathBuf::from(
            r"C:\Users\dev\AppData\Local\usage-maxxer\usage-maxxer.exe",
        ));
        assert_eq!(
            c,
            "C:/Users/dev/AppData/Local/usage-maxxer/usage-maxxer.exe statusline"
        );
        assert!(is_our_status_line(&serde_json::json!({ "command": c })));
    }
}
