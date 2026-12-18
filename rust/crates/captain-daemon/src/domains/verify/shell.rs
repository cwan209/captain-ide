//! The workspace's `verify.commands` (§4.10, §15): commands the person wrote in config.json, run by
//! the daemon in a task's worktree (§22.5: the daemon runs only what the person configured).

use std::path::Path;
use std::time::Duration;

use crate::domains::proc::{self, Spec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub command: String,
    pub ok: bool,
    /// Tail of stdout and stderr.
    pub output: String,
}

const OUTPUT_TAIL: usize = 3000;

pub async fn shell_command(command: &str, cwd: &Path, timeout: Duration) -> CommandResult {
    let out = proc::run(Spec {
        program: "sh",
        // stderr joins stdout so the tail keeps their order.
        args: vec!["-c".into(), format!("exec 2>&1; {command}")],
        cwd: Some(cwd),
        env: proc::host_env(),
        stdin: None,
        timeout,
        tail: OUTPUT_TAIL,
    })
    .await;
    // A silent failure (`test -f x`) would otherwise reach the person as an empty body.
    let why = if out.timed_out {
        format!("\n(timed out after {} s)", timeout.as_secs())
    } else if out.code == 0 {
        String::new()
    } else if out.code == proc::NOT_STARTED && !out.stderr.is_empty() {
        format!("\n{}", out.stderr)
    } else {
        format!("\n(exit code {})", out.code)
    };
    CommandResult {
        command: command.to_owned(),
        ok: out.code == 0 && !out.timed_out,
        output: format!("{}{why}", out.stdout).trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ok_and_failures_say_why() {
        let d = tempfile::tempdir().unwrap();
        let ok = shell_command("echo hi; echo err >&2", d.path(), Duration::from_secs(5)).await;
        assert!(ok.ok);
        assert_eq!(ok.output, "hi\nerr");
        let silent = shell_command("test -f nope", d.path(), Duration::from_secs(5)).await;
        assert!(!silent.ok);
        assert_eq!(silent.output, "(exit code 1)");
        let slow = shell_command("sleep 10", d.path(), Duration::from_millis(200)).await;
        assert!(!slow.ok);
        assert!(slow.output.contains("timed out"));
    }
}
