//! Child processes the daemon runs to completion (git, gh, verify.commands): output captured,
//! a timeout that kills the whole process group, never a prompt on the daemon's terminal.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// Exit code reported when the timeout killed the command (as `timeout(1)` does).
pub const TIMED_OUT: i32 = 124;
/// Exit code reported when the program could not be started (as a shell does).
pub const NOT_STARTED: i32 = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Spec<'a> {
    pub program: &'a str,
    pub args: Vec<String>,
    pub cwd: Option<&'a Path>,
    /// The whole environment of the child; nothing is inherited.
    pub env: BTreeMap<String, String>,
    pub stdin: Option<&'a str>,
    pub timeout: Duration,
    /// Keep only this many trailing bytes of each stream (0: keep all).
    pub tail: usize,
}

/// The daemon's own environment, as the base a caller filters.
#[must_use]
pub fn host_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

pub async fn run(spec: Spec<'_>) -> Output {
    let mut cmd = Command::new(spec.program);
    cmd.args(&spec.args)
        .env_clear()
        .envs(&spec.env)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own group, so a timeout reaches what a shell command started too.
        .process_group(0)
        .kill_on_drop(true);
    if let Some(cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Output {
                code: NOT_STARTED,
                stdout: String::new(),
                stderr: e.to_string(),
                timed_out: false,
            };
        }
    };
    let pid = child.id();
    if let (Some(input), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
        let input = input.to_owned();
        tokio::spawn(async move {
            // A child that exits without reading closes the pipe: not an error worth reporting.
            let _ = stdin.write_all(input.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let tail = spec.tail;
    let read_out = async move { read_all(out_pipe.as_mut(), tail).await };
    let read_err = async move { read_all(err_pipe.as_mut(), tail).await };
    let waited = tokio::time::timeout(spec.timeout, async {
        let (o, e, status) = tokio::join!(read_out, read_err, child.wait());
        (o, e, status)
    })
    .await;
    if let Ok((stdout, stderr, status)) = waited {
        return Output {
            code: status.ok().and_then(|s| s.code()).unwrap_or(1),
            stdout,
            stderr,
            timed_out: false,
        };
    }
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        // Already gone is fine.
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
    Output {
        code: TIMED_OUT,
        stdout: String::new(),
        stderr: format!("timed out after {} s", spec.timeout.as_secs()),
        timed_out: true,
    }
}

async fn read_all<R: tokio::io::AsyncRead + Unpin>(pipe: Option<&mut R>, tail: usize) -> String {
    let Some(pipe) = pipe else {
        return String::new();
    };
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if tail > 0 && buf.len() > tail * 2 {
                    buf.drain(..buf.len() - tail);
                }
            }
        }
    }
    if tail > 0 && buf.len() > tail {
        buf.drain(..buf.len() - tail);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, timeout_ms: u64) -> Spec<'static> {
        Spec {
            program: "sh",
            args: vec!["-c".into(), script.into()],
            env: host_env(),
            timeout: Duration::from_millis(timeout_ms),
            ..Spec::default()
        }
    }

    #[tokio::test]
    async fn captures_output_and_code() {
        let o = run(sh("echo out; echo err >&2; exit 3", 5000)).await;
        assert_eq!(o.code, 3);
        assert_eq!(o.stdout, "out\n");
        assert_eq!(o.stderr, "err\n");
    }

    #[tokio::test]
    async fn timeout_kills_the_group() {
        let started = std::time::Instant::now();
        let o = run(sh("sleep 30 & sleep 30; wait", 300)).await;
        assert!(o.timed_out);
        assert_eq!(o.code, TIMED_OUT);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn missing_program() {
        let o = run(Spec {
            program: "definitely-not-a-program-xyz",
            timeout: Duration::from_secs(1),
            ..Spec::default()
        })
        .await;
        assert_eq!(o.code, NOT_STARTED);
    }

    #[tokio::test]
    async fn stdin_and_tail() {
        let mut s = sh("cat; head -c 20000 /dev/zero | tr '\\0' x", 5000);
        s.stdin = Some("hello");
        s.tail = 100;
        let o = run(s).await;
        assert_eq!(o.stdout.len(), 100);
        assert!(o.stdout.chars().all(|c| c == 'x'));
    }
}
