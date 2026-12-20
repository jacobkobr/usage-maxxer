//! CLI executable discovery.
//!
//! GUI applications do not inherit the user's shell PATH on macOS, and on
//! Windows CLIs may be native executables, npm `.cmd` shims or installer
//! locations not on the GUI PATH. Discovery therefore combines the process
//! PATH, the login-shell PATH (macOS/Linux, resolved once with a timeout)
//! and well-known install locations.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(windows)]
const EXTS: &[&str] = &["exe", "cmd", "bat"];

/// Directories to search, in priority order, de-duplicated.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Some(path) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&path) {
            push(p);
        }
    }
    if let Some(shell_path) = login_shell_path() {
        for p in std::env::split_paths(shell_path) {
            push(p);
        }
    }
    for p in well_known_dirs() {
        push(p);
    }
    dirs
}

fn well_known_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let home = dirs::home_dir();
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            v.push(
                local
                    .join("Programs")
                    .join("OpenAI")
                    .join("Codex")
                    .join("bin"),
            );
            v.push(local.join("Programs").join("claude"));
            v.push(local.join("Microsoft").join("WinGet").join("Links"));
            v.push(local.join("pnpm"));
        }
        if let Some(roaming) = dirs::data_dir() {
            v.push(roaming.join("npm"));
        }
        if let Some(h) = &home {
            v.push(h.join(".local").join("bin"));
            v.push(h.join("scoop").join("shims"));
            v.push(h.join(".bun").join("bin"));
            v.push(h.join(".volta").join("bin"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(h) = &home {
            v.push(h.join(".local").join("bin"));
            v.push(h.join(".claude").join("local"));
            v.push(h.join(".npm-global").join("bin"));
            v.push(h.join(".bun").join("bin"));
            v.push(h.join(".volta").join("bin"));
            v.push(h.join(".cargo").join("bin"));
            v.push(h.join("Library").join("pnpm"));
        }
        v.push(PathBuf::from("/opt/homebrew/bin"));
        v.push(PathBuf::from("/usr/local/bin"));
        v.push(PathBuf::from("/usr/bin"));
    }
    v
}

/// PATH as seen by an interactive login shell. Resolved once per process,
/// bounded by a timeout so a slow shell profile cannot hang the app.
fn login_shell_path() -> Option<&'static OsString> {
    static CACHE: OnceLock<Option<OsString>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            #[cfg(windows)]
            {
                None
            }
            #[cfg(not(windows))]
            {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
                let out = run_with_timeout(
                    Command::new(shell).args(["-l", "-c", "printf %s \"$PATH\""]),
                    Duration::from_secs(3),
                )?;
                let s = String::from_utf8(out).ok()?;
                let s = s.trim();
                (!s.is_empty()).then(|| OsString::from(s))
            }
        })
        .as_ref()
}

fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// Locate a CLI by name (e.g. `codex`, `claude`).
pub fn find_executable(name: &str) -> Option<PathBuf> {
    find_in(name, &search_dirs())
}

pub fn find_in(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for d in dirs {
        #[cfg(windows)]
        {
            for ext in EXTS {
                let p = d.join(format!("{name}.{ext}"));
                if is_file(&p) {
                    return Some(p);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let p = d.join(name);
            if is_file(&p) {
                use std::os::unix::fs::PermissionsExt;
                if std::fs::metadata(&p)
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
                {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Build a command that runs a discovered CLI without flashing a console
/// window on Windows. Rust's std runs `.cmd`/`.bat` through `cmd.exe` with
/// safe argument escaping.
pub fn command_for(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    hide_window(&mut c);
    c
}

pub fn tokio_command_for(exe: &Path) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let mut c = tokio::process::Command::new(exe);
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }
    #[cfg(not(windows))]
    {
        tokio::process::Command::new(exe)
    }
}

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hide_window(_c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        _c.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Run a command, returning stdout if it exits successfully within `timeout`.
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
    hide_window(cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = Vec::new();
                if let Some(mut s) = child.stdout.take() {
                    use std::io::Read;
                    let _ = s.read_to_end(&mut out);
                }
                return status.success().then_some(out);
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `<cli> --version`, reduced to the first semantic-version-looking token.
pub fn cli_version(exe: &Path) -> Option<String> {
    let out = run_with_timeout(command_for(exe).arg("--version"), Duration::from_secs(8))?;
    parse_version(&String::from_utf8_lossy(&out))
}

pub fn parse_version(s: &str) -> Option<String> {
    s.split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .find(|t| {
            let t = t.trim_start_matches('v');
            let mut parts = t.split('.');
            parts
                .next()
                .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                && parts
                    .next()
                    .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|t| t.trim_start_matches('v').to_owned())
}

/// Compare dotted versions numerically; non-numeric parts compare as 0.
pub fn version_at_least(v: &str, min: &str) -> bool {
    let p = |s: &str| -> Vec<u64> {
        s.split(['.', '-', '+'])
            .take(3)
            .map(|x| x.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (p(v), p(min));
    for i in 0..3 {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    true
}

/// Git Bash, which Claude Code uses on Windows for status line commands.
#[cfg(windows)]
pub fn git_bash() -> Option<PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if let Some(p) = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").map(PathBuf::from) {
                if is_file(&p) {
                    return Some(p);
                }
            }
            let mut candidates = Vec::new();
            if let Some(git) = find_executable("git") {
                // <Git>\cmd\git.exe -> <Git>\bin\bash.exe
                if let Some(root) = git.parent().and_then(Path::parent) {
                    candidates.push(root.join("bin").join("bash.exe"));
                }
            }
            for base in [
                std::env::var_os("ProgramFiles"),
                std::env::var_os("ProgramW6432"),
            ]
            .into_iter()
            .flatten()
            {
                candidates.push(PathBuf::from(base).join("Git").join("bin").join("bash.exe"));
            }
            if let Some(local) = dirs::data_local_dir() {
                candidates.push(
                    local
                        .join("Programs")
                        .join("Git")
                        .join("bin")
                        .join("bash.exe"),
                );
            }
            candidates.into_iter().find(|p| is_file(p))
        })
        .clone()
}

/// 8.3 short path, used to avoid quoting issues when a path contains spaces.
#[cfg(windows)]
pub fn short_path(p: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = p
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated; `buf` is writable for its length.
    let n =
        unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    buf.truncate(n);
    Some(PathBuf::from(OsString::from_wide(&buf)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("codex-cli 0.179.0"), Some("0.179.0".into()));
        assert_eq!(
            parse_version("2.1.353 (Claude Code)"),
            Some("2.1.353".into())
        );
        assert_eq!(parse_version("v1.2.3"), Some("1.2.3".into()));
        assert_eq!(parse_version("no version here"), None);
    }

    #[test]
    fn version_comparison() {
        assert!(version_at_least("0.179.0", "0.40.0"));
        assert!(!version_at_least("0.39.9", "0.40.0"));
        assert!(version_at_least("2.1.80", "2.1.80"));
        assert!(version_at_least("2.10.0", "2.9.9"));
    }

    #[test]
    fn finds_executables_in_dirs_with_spaces_and_unicode() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Program Files ü").join("bin");
        std::fs::create_dir_all(&sub).unwrap();
        #[cfg(windows)]
        let f = sub.join("mycli.cmd");
        #[cfg(not(windows))]
        let f = sub.join("mycli");
        std::fs::write(&f, "echo hi").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            find_in("mycli", &[PathBuf::from("/nonexistent"), sub.clone()]),
            Some(f)
        );
        assert_eq!(find_in("othercli", &[sub]), None);
    }
}
