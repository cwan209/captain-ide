//! Which agent programs are on this computer, and whether the person is signed in to them. Quoll
//! takes the one that is ready where nobody chose (Luke 12/25: a new computer must not need a setup).
//! They answer from what they stored, without a call to a model.

use std::time::Duration;

use captain_adapters::pick::path_variable;
use serde_json::Value;
use tokio::time::Instant;

use super::proc::{NOT_STARTED, Output, Spec, TIMED_OUT, run};
use crate::config::DaemonConfig;

const ANSWERS_IN: Duration = Duration::from_secs(10);
/// How long an answer holds. A person who has just signed in must not wait for it.
const READY_FOR: Duration = Duration::from_secs(3600);
const NOT_READY_FOR: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Found {
    /// Not asked, or an answer nobody here can read: nothing is decided on it.
    #[default]
    Unknown,
    Missing,
    SignedOut,
    SignedIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Programs {
    pub claude: Found,
    pub codex: Found,
    /// Through the Antigravity CLI. Never taken by itself: it cannot plan or check yet.
    pub gemini: Found,
}

impl Programs {
    /// Claude cannot do the work here, and Codex can.
    #[must_use]
    pub fn only_codex(self) -> bool {
        matches!(self.claude, Found::Missing | Found::SignedOut) && self.codex == Found::SignedIn
    }
}

/// The last look at the programs.
#[derive(Debug, Default)]
pub struct Looks(tokio::sync::Mutex<Option<(Instant, Programs)>>);

impl Looks {
    /// What is known, asked again when it is old. Nothing in test runs, unless they ask for it.
    pub async fn known(&self, cfg: &DaemonConfig) -> Programs {
        if !cfg.flag("CAPTAIN_SIGN_IN_CHECK") {
            return Programs::default();
        }
        let mut last = self.0.lock().await;
        if let Some((at, found)) = *last {
            let holds = if found.claude == Found::SignedIn {
                READY_FOR
            } else {
                NOT_READY_FOR
            };
            if at.elapsed() < holds {
                return found;
            }
        }
        let found = look(cfg).await;
        *last = Some((Instant::now(), found));
        found
    }

    /// The last answer, however old, for one who cannot wait for a new one.
    #[must_use]
    pub fn last(&self) -> Programs {
        let last = self.0.try_lock().ok().and_then(|l| *l);
        last.map_or_else(Programs::default, |(_, found)| found)
    }

    /// Asked now, for a page that shows it.
    pub async fn fresh(&self, cfg: &DaemonConfig) -> Programs {
        *self.0.lock().await = None;
        self.known(cfg).await
    }
}

async fn look(cfg: &DaemonConfig) -> Programs {
    let ask = async |agent: &str, name: &str, args: &[&str]| {
        run(Spec {
            program: cfg.var(path_variable(agent)).unwrap_or(name),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            env: cfg.vars().clone(),
            timeout: ANSWERS_IN,
            ..Spec::default()
        })
        .await
    };
    let (claude, codex, gemini) = tokio::join!(
        ask("claude-code", "claude", &["auth", "status"]),
        ask("codex", "codex", &["login", "status"]),
        ask("gemini", "agy", &["login", "--status"]),
    );
    Programs {
        claude: claude_says(&claude),
        codex: code_says(&codex),
        gemini: code_says(&gemini),
    }
}

fn claude_says(out: &Output) -> Found {
    if out.code == NOT_STARTED {
        return Found::Missing;
    }
    let said: Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    match said["loggedIn"].as_bool() {
        Some(true) => Found::SignedIn,
        Some(false) => Found::SignedOut,
        None => Found::Unknown,
    }
}

/// Codex and agy say it with their exit code.
fn code_says(out: &Output) -> Found {
    match out.code {
        NOT_STARTED => Found::Missing,
        0 => Found::SignedIn,
        TIMED_OUT => Found::Unknown,
        _ => Found::SignedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    fn program(dir: &Path, name: &str, script: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    fn config(dir: &Path, claude: &str, codex: &str) -> DaemonConfig {
        let vars = [
            ("CAPTAIN_HOME", dir.to_str().unwrap()),
            ("CAPTAIN_SIGN_IN_CHECK", "1"),
            ("CAPTAIN_CLAUDE_PATH", claude),
            ("CAPTAIN_CODEX_PATH", codex),
            ("CAPTAIN_GEMINI_PATH", codex),
            ("PATH", "/usr/bin:/bin"),
        ];
        let vars = vars.map(|(k, v)| (k.to_owned(), v.to_owned()));
        DaemonConfig::from_vars(vars, dir).unwrap()
    }

    #[tokio::test]
    async fn what_the_programs_answer_is_read() {
        let d = tempfile::tempdir().unwrap();
        let out = program(
            d.path(),
            "claude",
            r#"echo '{"loggedIn": false}'
exit 1"#,
        );
        let on = program(d.path(), "codex", "echo 'Logged in using ChatGPT' >&2");
        let found = Looks::default().fresh(&config(d.path(), &out, &on)).await;
        assert_eq!(
            (found.claude, found.codex, found.gemini),
            (Found::SignedOut, Found::SignedIn, Found::SignedIn)
        );
        assert!(found.only_codex());

        let on = program(d.path(), "claude2", r#"echo '{"loggedIn": true}'"#);
        let found = Looks::default()
            .fresh(&config(d.path(), &on, "/nonexistent/codex"))
            .await;
        assert_eq!(
            (found.claude, found.codex, found.gemini),
            (Found::SignedIn, Found::Missing, Found::Missing)
        );
        assert!(!found.only_codex());
    }

    /// An older Claude Code without this command: the work goes to it as before.
    #[tokio::test]
    async fn an_answer_nobody_can_read_decides_nothing() {
        let d = tempfile::tempdir().unwrap();
        let old = program(d.path(), "claude", "echo 'unknown command' >&2; exit 1");
        let on = program(d.path(), "codex", "exit 0");
        let found = Looks::default().fresh(&config(d.path(), &old, &on)).await;
        assert_eq!(found.claude, Found::Unknown);
        assert!(!found.only_codex());
    }

    #[tokio::test]
    async fn a_test_run_starts_no_program() {
        let d = tempfile::tempdir().unwrap();
        let vars = [
            ("CAPTAIN_HOME", d.path().to_str().unwrap()),
            ("CAPTAIN_TEST", "1"),
        ];
        let vars = vars.map(|(k, v)| (k.to_owned(), v.to_owned()));
        let cfg = DaemonConfig::from_vars(vars, d.path()).unwrap();
        assert_eq!(Looks::default().fresh(&cfg).await, Programs::default());
    }
}
