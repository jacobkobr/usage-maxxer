//! Executes user-approved tasks through each provider's documented headless
//! mode, restricted to read-only operation:
//!
//! * Claude Code: `claude -p` with `--permission-mode dontAsk` and an
//!   allow-list of read-only tools; anything else is denied without
//!   prompting. Sessions are not persisted.
//! * Codex: `codex exec --sandbox read-only --ephemeral`.
//!
//! The prompt is passed on stdin (never on the command line, which avoids
//! shell-quoting problems with `.cmd` shims). The final answer is written to
//! a report file the user can open; the database only stores its path and
//! run metadata.

use crate::model::ProviderId;
use crate::providers::discovery::tokio_command_for;
use crate::tasks::TaskDef;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Tools a Claude task may use without approval.
pub const CLAUDE_READ_ONLY_TOOLS: &str =
    "Read,Grep,Glob,LS,Bash(git log:*),Bash(git status:*),Bash(git diff:*),Bash(git show:*),Bash(git branch:*)";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub stdin: String,
    /// For Codex the CLI writes the final message here itself.
    pub output_file: Option<PathBuf>,
}

pub fn build_command(task: &TaskDef, exe: &Path, report: &Path) -> Result<CommandSpec, String> {
    let cwd = PathBuf::from(
        task.working_dir
            .as_deref()
            .ok_or("task has no working directory")?,
    );
    let args: Vec<String> = match task.provider {
        ProviderId::Claude => vec![
            "-p".into(),
            "--output-format".into(),
            "json".into(),
            "--permission-mode".into(),
            "dontAsk".into(),
            "--allowedTools".into(),
            CLAUDE_READ_ONLY_TOOLS.into(),
            "--no-session-persistence".into(),
        ],
        ProviderId::Codex => vec![
            "exec".into(),
            "--sandbox".into(),
            "read-only".into(),
            "--skip-git-repo-check".into(),
            "--ephemeral".into(),
            "-C".into(),
            cwd.display().to_string(),
            "-o".into(),
            report.display().to_string(),
            "-".into(),
        ],
    };
    Ok(CommandSpec {
        program: exe.to_path_buf(),
        args,
        cwd,
        stdin: task.prompt.clone(),
        output_file: (task.provider == ProviderId::Codex).then(|| report.to_path_buf()),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOutcome {
    pub success: bool,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub report_written: bool,
    pub message: Option<String>,
}

/// Extract the answer text from `claude -p --output-format json` output.
pub fn parse_claude_json(stdout: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).map_err(|e| format!("unexpected output: {e}"))?;
    if v.get("is_error").and_then(serde_json::Value::as_bool) == Some(true) {
        let msg = v
            .get("result")
            .and_then(serde_json::Value::as_str)
            .or_else(|| v.get("subtype").and_then(serde_json::Value::as_str))
            .unwrap_or("Claude Code reported an error");
        return Err(msg.chars().take(300).collect());
    }
    v.get("result")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "no result in output".to_owned())
}

pub async fn execute(
    spec: &CommandSpec,
    provider: ProviderId,
    report: &Path,
    timeout: Duration,
) -> RunOutcome {
    if let Some(parent) = report.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut cmd = tokio_command_for(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return RunOutcome {
                success: false,
                timed_out: false,
                exit_code: None,
                report_written: false,
                message: Some(format!("could not start {}: {e}", spec.program.display())),
            }
        }
    };
    crate::process::adopt_child(&child);
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(spec.stdin.as_bytes()).await;
        let _ = stdin.shutdown().await;
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let collect = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(16 * 1024 * 1024).read_to_end(&mut out).await;
        }
        if let Some(s) = stderr.as_mut() {
            let _ = s.take(64 * 1024).read_to_end(&mut err).await;
        }
        let status = child.wait().await;
        (out, err, status)
    };
    let (out, err, status) = match tokio::time::timeout(timeout, collect).await {
        Ok(r) => r,
        Err(_) => {
            // `child` was moved into the future; dropping it kills the process.
            return RunOutcome {
                success: false,
                timed_out: true,
                exit_code: None,
                report_written: false,
                message: Some(format!(
                    "timed out after {} minutes",
                    timeout.as_secs() / 60
                )),
            };
        }
    };
    let code = status.ok().and_then(|s| s.code());
    let stdout_text = String::from_utf8_lossy(&out);
    let stderr_tail: String = String::from_utf8_lossy(&err)
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .join(" | ");
    match provider {
        ProviderId::Claude => match parse_claude_json(&stdout_text) {
            Ok(text) if code == Some(0) => {
                let written = std::fs::write(report, text).is_ok();
                RunOutcome {
                    success: true,
                    timed_out: false,
                    exit_code: code,
                    report_written: written,
                    message: None,
                }
            }
            Ok(_) | Err(_) => RunOutcome {
                success: false,
                timed_out: false,
                exit_code: code,
                report_written: false,
                message: Some(parse_claude_json(&stdout_text).err().unwrap_or(stderr_tail)),
            },
        },
        ProviderId::Codex => {
            let written = report.is_file();
            RunOutcome {
                success: code == Some(0) && written,
                timed_out: false,
                exit_code: code,
                report_written: written,
                message: (code != Some(0) || !written).then(|| {
                    if stderr_tail.is_empty() {
                        "Codex exited without writing a result".to_owned()
                    } else {
                        stderr_tail
                    }
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{SchedulingMode, TaskAction, TaskTemplate};

    fn task(p: ProviderId) -> TaskDef {
        TaskDef {
            id: 1,
            name: "t".into(),
            provider: p,
            template: TaskTemplate::CommitSummary,
            prompt: "Summarize \"recent\" commits & stuff".into(),
            working_dir: Some("C:/My Repos/ünïcode".into()),
            time_min: 420,
            weekdays: [true; 7],
            timezone: None,
            mode: SchedulingMode::Manual,
            bounds: None,
            estimated_cost_percent: None,
            action: TaskAction::Run,
            enabled: true,
            catch_up_minutes: 60,
            timeout_minutes: 15,
            max_runs_per_day: 3,
        }
    }

    #[test]
    fn claude_command_is_read_only_and_prompt_on_stdin() {
        let spec = build_command(
            &task(ProviderId::Claude),
            Path::new("claude"),
            Path::new("r.md"),
        )
        .unwrap();
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--permission-mode", "dontAsk"]));
        assert!(spec.args.contains(&"--no-session-persistence".to_owned()));
        assert!(!spec
            .args
            .iter()
            .any(|a| a.contains("Edit") || a.contains("Write") || a.contains("bypass")));
        assert!(
            !spec.args.iter().any(|a| a.contains("Summarize")),
            "prompt not on the command line"
        );
        assert_eq!(spec.stdin, "Summarize \"recent\" commits & stuff");
        assert_eq!(spec.cwd, PathBuf::from("C:/My Repos/ünïcode"));
    }

    #[test]
    fn codex_command_is_sandboxed() {
        let spec = build_command(
            &task(ProviderId::Codex),
            Path::new("codex"),
            Path::new("out/r.md"),
        )
        .unwrap();
        assert!(spec
            .args
            .windows(2)
            .any(|w| w == ["--sandbox", "read-only"]));
        assert!(spec.args.contains(&"--ephemeral".to_owned()));
        assert_eq!(spec.args.last().map(String::as_str), Some("-"));
        assert!(!spec.args.iter().any(|a| a.contains("dangerously")));
        assert_eq!(spec.output_file, Some(PathBuf::from("out/r.md")));
    }

    #[test]
    fn parses_claude_json() {
        assert_eq!(
            parse_claude_json(r#"{"type":"result","is_error":false,"result":"All good"}"#).unwrap(),
            "All good"
        );
        assert!(
            parse_claude_json(r#"{"is_error":true,"result":"Usage limit reached"}"#)
                .unwrap_err()
                .contains("Usage limit")
        );
        assert!(parse_claude_json("garbage").is_err());
    }
}
