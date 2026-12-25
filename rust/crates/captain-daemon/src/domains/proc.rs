//! Child processes the daemon runs to completion (git, gh, verify.commands): output captured,
//! a timeout that kills the whole process group, never a prompt on the daemon's terminal.

use std::collections::BTreeMap;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// Exit code reported when the timeout killed the command (as `timeout(1)` does).
pub const TIMED_OUT: i32 = 124;
/// Exit code reported when the program could not be started (as a shell does).
pub const NOT_STARTED: i32 = 127;
/// Added to the signal that killed the command (as a shell does): it ended without an answer, and
/// 1 is an answer ("no") of many git commands.
pub const KILLED_BY: i32 = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// It ended, and what it had left running was stopped ([`Spec::linger`]).
    pub left_running: bool,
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
    /// How long the group gets to clean up after itself (SIGTERM) before it is killed, for a
    /// program that leaves a mess when it dies at once. `None`: killed at once.
    pub grace: Option<Duration>,
    /// How long after the program ended what it left running may keep its output open, before that
    /// is stopped. `None`: until the timeout, for programs that hand their work to a child.
    pub linger: Option<Duration>,
    /// Gets the child's pid once it runs, for a later daemon to find what this one left running.
    pub pid_file: Option<&'a Path>,
    /// Told the child's pid once it runs.
    pub pid: Option<&'a watch::Sender<i32>>,
    /// Collects the output here, for others to read while the program runs.
    pub said: Option<&'a Said>,
}

/// Asks a group to end when the call is dropped (the daemon stops, nobody wants the answer any more)
/// before its child ended.
struct EndOnDrop(Option<Pid>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = killpg(group, Signal::SIGTERM);
        }
    }
}

/// `git` said "No such file or directory", and nobody could tell that git was what is missing.
/// `None`: something else failed, such as a working directory that is gone.
fn not_found(program: &str, cwd: Option<&Path>, e: &std::io::Error) -> Option<String> {
    let here = cwd.is_none_or(Path::is_dir);
    (e.kind() == std::io::ErrorKind::NotFound && here && !program.contains('/')).then(|| {
        format!("{program} is not installed, or not on the daemon's PATH (`capi doctor` checks)")
    })
}

/// An agent's arguments without NUL characters, which no program takes: a prompt also quotes files
/// and words that were stored long ago.
pub fn spawnable(args: &[String]) -> impl Iterator<Item = String> + '_ {
    args.iter().map(|a| a.replace('\0', ""))
}

/// Why an agent could not be started, and what to do when its program is what is missing.
#[must_use]
pub fn cannot_start(program: &str, cwd: &Path, e: &std::io::Error) -> CaptainError {
    // The system names no file: "spawn claude: No such file or directory" sent the person to look
    // for claude (exploratory test 12/23).
    if e.kind() == std::io::ErrorKind::NotFound && !cwd.is_dir() {
        let gone = format!("{} does not exist", cwd.display());
        return CaptainError::new(ErrorCode::Internal, gone);
    }
    let Some(missing) = not_found(program, Some(cwd), e) else {
        return CaptainError::new(ErrorCode::Internal, format!("spawn {program}: {e}"));
    };
    let hint = if program == "claude" {
        "install Claude Code (https://docs.claude.com/en/docs/claude-code) and sign in. If `claude` works in your terminal, it has moved since Quoll was installed: run `capi daemon install` there"
    } else if program == "codex" {
        "install the Codex CLI (`brew install --cask codex`) and sign in with `codex login`. If `codex` works in your terminal, it came after Quoll was installed: run `capi daemon install` there"
    } else if program == "agy" {
        "install the Antigravity CLI, which runs Gemini (`brew install --cask antigravity-cli`), start `agy` once in your terminal and sign in. If `agy` works there, it came after Quoll was installed: run `capi daemon install` there"
    } else {
        "install it, then restart the daemon"
    };
    CaptainError::new(ErrorCode::Internal, missing).with_hint(hint)
}

/// The daemon's own environment, as the base a caller filters. A variable that is not UTF-8 (an old
/// shell prompt) is left out: it kept the daemon from starting at all (exploratory I61, 12/23).
#[must_use]
pub fn host_env() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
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
        .kill_on_drop(spec.grace.is_none());
    if let Some(cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Output {
                code: NOT_STARTED,
                stdout: String::new(),
                stderr: not_found(spec.program, spec.cwd, &e).unwrap_or_else(|| e.to_string()),
                timed_out: false,
                left_running: false,
            };
        }
    };
    let group = child
        .id()
        .and_then(|p| i32::try_from(p).ok())
        .map(Pid::from_raw);
    // The person's own command (`linger`) is a shell: killing only that leaves its tests running.
    let mut end = EndOnDrop(group.filter(|_| spec.grace.is_some() || spec.linger.is_some()));
    if let (Some(file), Some(pid)) = (spec.pid_file, group)
        && let Err(e) = std::fs::write(file, pid.to_string())
    {
        tracing::warn!(file = %file.display(), error = %e, "could not note a child's pid");
    }
    if let (Some(tell), Some(pid)) = (spec.pid, group) {
        tell.send_replace(pid.as_raw());
    }
    if let (Some(input), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
        let input = input.to_owned();
        tokio::spawn(async move {
            // A child that exits without reading closes the pipe: not an error worth reporting.
            let _ = stdin.write_all(input.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let tail = spec.tail;
    let (own, err) = (Said::default(), Said::default());
    let out = spec.said.unwrap_or(&own);
    let mut ended = Box::pin(until_ended(&mut child, &spec, out, &err));
    let waited = tokio::time::timeout(spec.timeout, &mut ended).await;
    if let Ok((status, left_running)) = waited {
        end.0 = None;
        drop(ended);
        if let Some(group) = group.filter(|_| left_running) {
            let _ = killpg(group, Signal::SIGKILL);
        }
        return Output {
            code: status.ok().map_or(1, exit_code),
            stdout: said(out, tail),
            stderr: said(&err, tail),
            timed_out: false,
            left_running,
        };
    }
    if let Some(group) = group {
        if let Some(grace) = spec.grace {
            let _ = killpg(group, Signal::SIGTERM);
            // Still reading: a closed pipe would kill it at the first word it says about ending.
            let _ = tokio::time::timeout(grace, &mut ended).await;
        }
        drop(ended);
        // Whatever is left of the group; already gone is fine.
        let _ = killpg(group, Signal::SIGKILL);
        // Reaped, so that nobody takes the zombie for a process still at work.
        let _ = child.wait().await;
    }
    end.0 = None;
    Output {
        code: TIMED_OUT,
        // What it said until then is all that shows where it hung.
        stdout: said(out, tail),
        stderr: format!("timed out after {} s", spec.timeout.as_secs()),
        timed_out: true,
        left_running: false,
    }
}

/// The child's status, and whether what it left running still held its output at the end.
async fn until_ended(
    child: &mut Child,
    spec: &Spec<'_>,
    out: &Said,
    err: &Said,
) -> (std::io::Result<ExitStatus>, bool) {
    let (mut out_pipe, mut err_pipe) = (child.stdout.take(), child.stderr.take());
    let mut read = std::pin::pin!(async {
        tokio::join!(
            read_all(out_pipe.as_mut(), spec.tail, out),
            read_all(err_pipe.as_mut(), spec.tail, err)
        );
    });
    let mut closed = false;
    let mut waited = std::pin::pin!(child.wait());
    let status = loop {
        tokio::select! {
            s = &mut waited => break s,
            () = &mut read, if !closed => closed = true,
        }
    };
    let left = match spec.linger {
        _ if closed => false,
        None => {
            read.await;
            false
        }
        Some(linger) => tokio::time::timeout(linger, read).await.is_err(),
    };
    (status, left)
}

fn exit_code(s: ExitStatus) -> i32 {
    s.code()
        .unwrap_or_else(|| s.signal().map_or(1, |n| KILLED_BY + n))
}

/// What a stream said so far: kept outside the reader, which may be given up on.
pub type Said = Mutex<Vec<u8>>;

#[must_use]
pub fn said(said: &Said, tail: usize) -> String {
    let buf = said.lock().unwrap_or_else(PoisonError::into_inner);
    let from = if tail == 0 {
        0
    } else {
        buf.len().saturating_sub(tail)
    };
    String::from_utf8_lossy(&buf[from..]).into_owned()
}

async fn read_all<R: tokio::io::AsyncRead + Unpin>(pipe: Option<&mut R>, tail: usize, said: &Said) {
    let Some(pipe) = pipe else {
        return;
    };
    let mut chunk = vec![0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut buf = said.lock().unwrap_or_else(PoisonError::into_inner);
                buf.extend_from_slice(&chunk[..n]);
                if tail > 0 && buf.len() > tail * 2 {
                    let old = buf.len() - tail;
                    buf.drain(..old);
                }
            }
        }
    }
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
    async fn a_killed_command_gave_no_answer() {
        assert_eq!(run(sh("kill -9 $$", 5000)).await.code, KILLED_BY + 9);
    }

    #[tokio::test]
    async fn what_a_finished_command_left_running_is_not_waited_for() {
        let d = tempfile::tempdir().unwrap();
        let spec = Spec {
            cwd: Some(d.path()),
            linger: Some(Duration::from_millis(200)),
            ..sh("(sleep 1; touch alive; sleep 30) & echo ready", 10_000)
        };
        let o = run(spec).await;
        assert_eq!((o.code, o.timed_out, o.left_running), (0, false, true));
        assert_eq!(o.stdout, "ready\n");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(!d.path().join("alive").exists(), "it still runs");
        // Without it a program's children may still be at its work.
        let o = run(sh("(sleep 0.3; echo late) & echo now", 10_000)).await;
        assert_eq!(o.stdout, "now\nlate\n");
    }

    #[tokio::test]
    async fn a_command_that_hangs_shows_what_it_said() {
        let o = run(sh("echo connecting; sleep 30", 300)).await;
        assert!(o.timed_out);
        assert_eq!(o.stdout, "connecting\n");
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
    async fn a_dropped_command_takes_what_its_shell_started_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let went_on = dir.path().join("went-on");
        let script = format!("(sleep 1; touch {}) & wait", went_on.display());
        let spec = Spec {
            linger: Some(Duration::from_secs(1)),
            ..sh(&script, 20_000)
        };
        let dropped = tokio::time::timeout(Duration::from_millis(300), run(spec)).await;
        assert!(dropped.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!went_on.exists());
    }

    #[tokio::test]
    async fn with_a_grace_the_child_cleans_up_after_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (lock, pid) = (dir.path().join("lock"), dir.path().join("pid"));
        let script = format!(
            "trap 'echo ending >&2; rm {0}; exit 1' TERM; touch {0}; while :; do sleep 0.1; done",
            lock.display()
        );
        // Git cleans up after a closed pipe too; a shell just dies of it.
        let quiet = format!("exec 2>/dev/null; {script}");
        let spec = |script| Spec {
            grace: Some(Duration::from_secs(5)),
            pid_file: Some(&pid),
            ..sh(script, 500)
        };
        assert!(run(spec(&script)).await.timed_out);
        assert!(!lock.exists());
        let n: i32 = std::fs::read_to_string(&pid).unwrap().parse().unwrap();
        assert!(nix::sys::signal::kill(Pid::from_raw(n), None).is_err());
        // The same when the caller goes away, as at a daemon stop.
        let dropped = tokio::time::timeout(Duration::from_millis(300), run(spec(&quiet))).await;
        assert!(dropped.is_err());
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if !lock.exists() {
                return;
            }
        }
        panic!("the child was not asked to end");
    }

    #[test]
    fn a_folder_that_is_gone_is_not_a_missing_program() {
        let e = std::io::Error::from(std::io::ErrorKind::NotFound);
        let gone = cannot_start("claude", Path::new("/nowhere/t_1"), &e);
        assert_eq!(gone.body.message, "/nowhere/t_1 does not exist");
        let missing = cannot_start("claude", Path::new("/"), &e);
        assert!(missing.body.message.starts_with("claude is not installed"));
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
