//! Doctor's checks that read only files and PATH, so tests can run them against a temp home.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_client::settings::{Problem, problems};
use captain_protocol::{CaptainError, Id, IdKind};
use serde::Serialize;
use serde_json::Value;

use super::Env;
use super::doctor::Deps;
use super::job::other_home;
use super::launchd::plist_env_value;
use super::layout::CLI_NAME;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: String,
    pub status: CheckStatus,
    pub summary: String,
    /// What to run or change, when it is not ok.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Check {
    pub fn new(id: &str, status: CheckStatus, summary: impl Into<String>) -> Self {
        Self {
            id: id.to_owned(),
            status,
            summary: summary.into(),
            fix: None,
        }
    }

    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 == 0o111)
}

/// Every executable file named `name` on PATH, in order, without duplicate directories.
#[must_use]
pub fn on_path(name: &str, path_var: Option<&str>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for dir in path_var.unwrap_or("").split(':') {
        if dir.is_empty() || !seen.insert(dir) {
            continue;
        }
        let p = Path::new(dir).join(name);
        if is_executable(&p) {
            out.push(p);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalHook {
    pub file: PathBuf,
    pub event: String,
    pub command: String,
}

/// Hooks from the person's own Claude Code settings. Claude merges them into every session it
/// starts, Captain's agents included, so a global Stop or `PermissionRequest` hook can block or
/// answer for them.
#[must_use]
pub fn global_claude_hooks(claude_dir: &Path) -> Vec<GlobalHook> {
    let mut out = Vec::new();
    for name in ["settings.json", "settings.local.json"] {
        let file = claude_dir.join(name);
        let Some(parsed) = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let Some(hooks) = parsed.get("hooks").and_then(Value::as_object) else {
            continue;
        };
        for (event, groups) in hooks {
            for g in groups.as_array().into_iter().flatten() {
                for h in g
                    .get("hooks")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    out.push(GlobalHook {
                        file: file.clone(),
                        event: event.clone(),
                        command: h
                            .get("command")
                            .and_then(Value::as_str)
                            .unwrap_or("(non-command hook)")
                            .to_owned(),
                    });
                }
            }
        }
    }
    out
}

#[must_use]
pub fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    } else {
        s.to_owned()
    }
}

/// The oldest Claude Code Captain was tried with. An older one may refuse the arguments Captain
/// starts it with, and end at once (exploratory test U17, 12/22).
const OLDEST_CLAUDE: [u32; 3] = [2, 1, 346];

/// `said`: the first line of `claude --version`, "2.1.353 (Claude Code)".
#[must_use]
pub fn claude_version_check(path: &str, said: &str) -> Check {
    let version: Option<Vec<u32>> = said
        .split_whitespace()
        .next()
        .and_then(|v| v.split('.').map(|n| n.parse().ok()).collect());
    if version.is_some_and(|v| v.as_slice() < OLDEST_CLAUDE.as_slice()) {
        let [a, b, c] = OLDEST_CLAUDE;
        return Check::new(
            "claude",
            CheckStatus::Warn,
            format!(
                "{path} {said} is older than {a}.{b}.{c}, the oldest one Captain was tried with: agents may end as soon as they start"
            ),
        )
        .fix("claude update".to_owned());
    }
    Check::new("claude", CheckStatus::Ok, format!("{path} {said}"))
}

#[must_use]
pub fn claude_hooks_check(hooks: &[GlobalHook]) -> Check {
    if hooks.is_empty() {
        return Check::new(
            "claude-hooks",
            CheckStatus::Ok,
            "no global Claude Code hooks",
        );
    }
    let mut events: Vec<&str> = Vec::new();
    for h in hooks {
        if !events.contains(&h.event.as_str()) {
            events.push(&h.event);
        }
    }
    let shown: Vec<String> = hooks
        .iter()
        .take(3)
        .map(|h| format!("{}: {}", h.event, short(&h.command, 50)))
        .collect();
    Check::new(
        "claude-hooks",
        CheckStatus::Warn,
        format!(
            "{} global hook(s) also run in every Captain agent ({}): {}",
            hooks.len(),
            events.join(", "),
            shown.join("; ")
        ),
    )
    .fix("make them exit early when CAPTAIN_RUN_ID is set, or move them to project settings")
}

/// The daemon writes `projects[<worktree>].hasTrustDialogAccepted` in `~/.claude.json` and refuses
/// when it cannot parse the file; agents in new worktrees then stop at Claude's trust prompt (§8.2).
#[must_use]
pub fn claude_trust_file(file: &Path) -> Check {
    let f = file.display();
    let Ok(text) = std::fs::read(file) else {
        return Check::new(
            "claude-trust",
            CheckStatus::Ok,
            format!("{f} not there yet (claude creates it)"),
        );
    };
    let Ok(parsed) = serde_json::from_slice::<Value>(&text) else {
        return Check::new(
            "claude-trust",
            CheckStatus::Warn,
            format!(
                "{f} is not valid JSON: Captain will not record worktree trust, agents stop at the trust prompt"
            ),
        )
        .fix("start claude once so it rewrites the file, or fix it by hand");
    };
    if parsed.get("projects").is_some_and(|p| !p.is_object()) {
        return Check::new(
            "claude-trust",
            CheckStatus::Warn,
            format!(
                "{f} has an unexpected \"projects\" shape: Captain will not record worktree trust"
            ),
        );
    }
    Check::new("claude-trust", CheckStatus::Ok, format!("{f} readable"))
}

/// Agents work in git worktrees: without git every code task is refused, as "not a git repository".
pub(super) fn git_check(git: Option<&PathBuf>, d: &Deps<'_>) -> Check {
    let fix = if d.macos {
        "xcode-select --install"
    } else {
        "install git with your package manager, then restart the daemon"
    };
    let Some(git) = git else {
        return Check::new(
            "git",
            CheckStatus::Fail,
            "git is not on the daemon's PATH: tasks on code cannot start",
        )
        .fix(fix);
    };
    let git = git.display().to_string();
    let v = (d.exec)(&git, &["--version"], Duration::from_secs(10));
    if v.code == 0 {
        return Check::new("git", CheckStatus::Ok, format!("{git} {}", v.stdout.trim()));
    }
    // A Mac without the command line tools has a `git` that only offers to install them.
    let said = short(v.stderr.trim(), 70);
    Check::new(
        "git",
        CheckStatus::Fail,
        format!("{git} does not run: {said}"),
    )
    .fix(fix)
}

/// `gh` opens and watches PRs. Captain works without it, so its absence only warns.
pub(super) fn gh_check(gh: Option<&PathBuf>, d: &Deps<'_>) -> Check {
    let without = "Captain opens and follows no GitHub PRs";
    let Some(gh) = gh else {
        return Check::new(
            "gh",
            CheckStatus::Warn,
            format!("gh is not on the daemon's PATH: {without}"),
        )
        .fix("if you use GitHub: install https://cli.github.com, then gh auth login");
    };
    let gh = gh.display().to_string();
    // Reads what is stored; `gh auth status` would ask GitHub.
    if (d.exec)(&gh, &["auth", "token"], Duration::from_secs(10)).code == 0 {
        return Check::new("gh", CheckStatus::Ok, format!("{gh}, signed in"));
    }
    Check::new(
        "gh",
        CheckStatus::Warn,
        format!("{gh} is not signed in: {without}"),
    )
    .fix("gh auth login")
}

/// The `LaunchAgent` under our label starts another Captain home: `capi daemon install` refuses, so
/// it is no advice here.
pub(super) fn label_taken_check(home: &Path, label: &str, plist: &str) -> Option<Check> {
    let other = other_home(home, "", plist)?;
    let summary = format!("{label} is the daemon of {}", other.display());
    Some(Check::new("launchd", CheckStatus::Warn, summary).fix(format!(
        "launchd tells homes apart by the name of their folder: give this one another name, or run its daemon in a terminal: {CLI_NAME} daemon run"
    )))
}

/// The daemon says it may not read the workspace. This terminal may still read it: macOS gives each
/// program its own permission.
pub(super) fn workspace_closed(d: &Deps<'_>) -> Option<Check> {
    closed_check(&(d.probe)().then(|| (d.repos)().err())??)
}

fn closed_check(e: &CaptainError) -> Option<Check> {
    let said = &e.body.message;
    said.starts_with("Captain may not read ").then(|| {
        Check::new("workspace", CheckStatus::Fail, said.clone())
            .fix(e.body.hint.clone().unwrap_or_default())
    })
}

/// The workspace a running daemon has. One started by hand got it from that shell, which neither
/// this one's environment nor a `LaunchAgent` shows.
pub(super) fn daemon_workspace(d: &Deps<'_>) -> Option<String> {
    let repos = (d.probe)().then(|| (d.repos)().ok())??;
    Some(repos.get("workspace")?.as_str()?.to_owned())
}

/// The line that puts `~/.local/bin` on PATH, for the person's own shell.
#[must_use]
pub fn path_line(shell: Option<&str>) -> String {
    let line = |rc: &str| format!("echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> {rc}");
    match shell.and_then(|s| s.rsplit('/').next()) {
        Some("fish") => "fish_add_path ~/.local/bin".to_owned(),
        Some("bash") => line("~/.bashrc"),
        Some("zsh") | None => line("~/.zshrc"),
        Some(_) => line("~/.profile"),
    }
}

/// The workspace the daemon works in: one repository, or a directory of them (§15.1).
#[must_use]
pub fn workspace_check(ws: Option<&str>, macos: bool) -> Check {
    // Without launchd nothing remembers the workspace: the person gives it with each start.
    let set = if macos {
        "CAPTAIN_WORKSPACE=<dir> capi daemon install"
    } else {
        "CAPTAIN_WORKSPACE=<dir> capi daemon run"
    };
    // launchd, and an app opened from the Dock, start the daemon in `/`.
    match ws.filter(|w| !w.is_empty() && *w != "/") {
        None => Check::new(
            "workspace",
            CheckStatus::Warn,
            "no workspace set: Captain finds no repositories",
        )
        .fix(format!(
            "{set}, where <dir> is a repository or a directory of them"
        )),
        Some(w) if !Path::new(w).exists() => Check::new(
            "workspace",
            CheckStatus::Fail,
            format!("{w} does not exist"),
        )
        .fix(format!(
            "create it, or: {set}, where <dir> is a repository or a directory of them"
        )),
        Some(w) if !Path::new(w).join(".git").exists() => Check::new(
            "workspace",
            CheckStatus::Ok,
            format!(
                "{w} (not a repository itself: each top-level task picks one with --repo, or --no-repo)"
            ),
        ),
        Some(w) => Check::new("workspace", CheckStatus::Ok, w),
    }
}

/// Captain starts in the workspace, so Claude must trust it first. Untrusted, Captain stops at
/// Claude's trust check and waits for the person, which on a first install reads as a hang
/// (Luke 12/21). Claude also takes a trusted parent directory as trust for what is under it.
#[must_use]
pub fn workspace_trust_check(claude_json: &Path, ws: Option<&str>) -> Option<Check> {
    // `/` is no workspace (`workspace_check` says so): trusting the whole disk is no advice.
    let ws = ws.filter(|w| !w.is_empty() && *w != "/" && Path::new(w).is_dir())?;
    let projects = std::fs::read(claude_json)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("projects").cloned());
    let accepted = |dir: &Path| {
        projects
            .as_ref()
            .and_then(|p| p.get(dir.to_string_lossy().as_ref()))
            .and_then(|e| e.get("hasTrustDialogAccepted"))
            == Some(&Value::Bool(true))
    };
    let real = std::fs::canonicalize(ws).unwrap_or_else(|_| PathBuf::from(ws));
    let trusted = [Path::new(ws), real.as_path()]
        .iter()
        .any(|d| d.ancestors().any(accepted));
    Some(if trusted {
        Check::new(
            "workspace-trust",
            CheckStatus::Ok,
            format!("Claude trusts {ws}"),
        )
    } else {
        Check::new(
            "workspace-trust",
            CheckStatus::Warn,
            format!("Claude has not been trusted in {ws}: Captain waits there until you trust it"),
        )
        .fix(format!(
            "answer Captain's trust card in Needs you with 信任 (trust), or run claude in {ws} once and choose \"Yes, I trust this folder\""
        ))
    })
}

/// The longest path a Unix socket may have: 104 bytes with the closing zero on macOS, 108 on Linux.
const fn max_socket_path(macos: bool) -> usize {
    if macos { 103 } else { 107 }
}

/// Each agent has a socket inside its run's folder. In a home with a long path the daemon runs, and
/// every agent fails to start.
#[must_use]
pub fn home_length_check(home: &Path, macos: bool) -> Option<Check> {
    let run = Id::new(IdKind::Run);
    let inside = Path::new("/runs").join(run.as_str()).join("inbox.sock");
    let room = max_socket_path(macos) - inside.as_os_str().len();
    let len = home.as_os_str().len();
    (len > room).then(|| {
        Check::new(
            "home-path",
            CheckStatus::Fail,
            format!(
                "{} is {len} bytes long, over {room}: no agent can start (their sockets are inside it)",
                home.display()
            ),
        )
        .fix("set CAPTAIN_HOME to a shorter path and install again")
    })
}

/// The data directory holds the DB and user.key: nobody else may read it.
#[must_use]
pub fn home_check(home: &Path) -> Option<Check> {
    let mode = std::fs::metadata(home).ok()?.permissions().mode() & 0o777;
    let h = home.display();
    Some(if mode.trailing_zeros() >= 6 {
        Check::new("home", CheckStatus::Ok, format!("{h} (0{mode:o})"))
    } else {
        Check::new(
            "home",
            CheckStatus::Warn,
            format!("{h} is readable by others (0{mode:o})"),
        )
        .fix(format!("chmod 700 '{h}'"))
    })
}

const HOUR_MS: i64 = 3_600_000;

/// The shell reaches the network through a proxy and the installed daemon does not know it: agents
/// then cannot reach Claude. Its address stays out of the text, it may hold a password.
#[must_use]
pub fn proxy_check(env: &Env, plist: &str) -> Option<Check> {
    let known = |k: &str| plist_env_value(plist, k).is_some();
    let of_shell = PROXY
        .iter()
        .find(|k| env.get(k).is_some_and(|v| !v.is_empty()))?;
    (!plist.is_empty() && !PROXY.iter().any(|k| known(k))).then(|| {
        Check::new(
            "proxy",
            CheckStatus::Warn,
            format!("this shell uses a proxy ({of_shell}), the daemon and its agents do not"),
        )
        .fix(format!(
            "{CLI_NAME} daemon install (from this shell, once no run is working)"
        ))
    })
}

const PROXY: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

fn age(ms: i64) -> String {
    let h = ms / HOUR_MS;
    if h < 1 {
        "under an hour".into()
    } else if h < 48 {
        format!("{h}h")
    } else {
        format!("{}d", h / 24)
    }
}

/// A `config.json` the daemon ignores, in part or as a whole: only its log says so.
pub(super) fn config_check(home: &Path) -> Option<Check> {
    let path = home.join("config.json");
    let why = match std::fs::read_to_string(&path) {
        Ok(raw) => match problems(&raw).as_slice() {
            [] => return None,
            [Problem::Unreadable(why)] => why.clone(),
            some => return Some(ignored_settings(&path, some)),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => e.to_string(),
    };
    Some(
        Check::new(
            "config",
            CheckStatus::Fail,
            format!(
                "all settings are ignored: {} is broken ({why})",
                path.display()
            ),
        )
        .fix("correct the file; agents ask before more calls until then"),
    )
}

fn ignored_settings(path: &Path, problems: &[Problem]) -> Check {
    let said: Vec<String> = problems
        .iter()
        .map(|p| match p {
            Problem::Unreadable(why) => why.clone(),
            Problem::Unknown(key) => format!("nothing reads \"{key}\""),
            Problem::Value {
                key,
                value,
                allowed,
            } => format!("{key} is {value}, not one of: {}", allowed.join(", ")),
        })
        .collect();
    let strict = problems.iter().any(Problem::makes_agents_strict);
    let (status, fix) = if strict {
        (
            CheckStatus::Fail,
            "correct it; until then all of \"agents\" is ignored and agents run in the strict mode (acceptEdits, sandbox)",
        )
    } else {
        (
            CheckStatus::Warn,
            "correct the name or value, or take it out",
        )
    };
    Check::new(
        "config",
        status,
        format!("{}: {}", path.display(), said.join("; ")),
    )
    .fix(fix)
}

/// How old the newest daily DB backup is (§5.7), from `db.backups`: a schedule that stopped
/// working warns.
#[must_use]
pub fn db_backup_check(backups: &Value, now_ms: i64) -> Option<Check> {
    let dir = backups.get("dir")?.as_str()?;
    let auto = backups.get("auto")?;
    let enabled = auto.get("enabled")?.as_bool()?;
    let interval_min = auto.get("intervalMinutes")?.as_i64()?;
    let schedule = if enabled {
        ""
    } else {
        " (daily backups are off: CAPTAIN_DB_BACKUP=0)"
    };
    let last = backups
        .get("items")?
        .as_array()?
        .iter()
        .find(|b| b.get("kind").and_then(Value::as_str) == Some("daily"));
    let Some(last) = last else {
        return Some(
            Check::new(
                "db-backup",
                CheckStatus::Warn,
                format!("no DB backup in {dir} yet{schedule}"),
            )
            .fix("capi db backup"),
        );
    };
    let at = captain_daemon::clock::ms_from_iso(last.get("at")?.as_str()?)?;
    let ms = now_ms - at;
    // Two intervals: one missed run (a sleeping laptop) is normal, two is not.
    let stale = ms > 2 * interval_min * 60_000;
    let c = Check::new(
        "db-backup",
        if stale {
            CheckStatus::Warn
        } else {
            CheckStatus::Ok
        },
        format!(
            "last DB backup {} ago: {}{schedule}",
            age(ms),
            last.get("path")?.as_str()?
        ),
    );
    Some(if stale { c.fix("capi db backup") } else { c })
}

/// Connectors agents cannot use now, each with its reason (an expired sign-in says how to sign in
/// again). `None` without connectors, or from a daemon that answers in another shape.
#[must_use]
pub fn connectors_check(list: &Value) -> Option<Check> {
    let items = list.get("items")?.as_array()?;
    let text = |c: &Value, key: &str| c.get(key).and_then(Value::as_str).map(str::to_owned);
    let broken: Vec<String> = items
        .iter()
        .filter(|c| text(c, "state").as_deref() == Some("error"))
        .filter_map(|c| {
            let why = text(c, "lastError").unwrap_or_else(|| "error".into());
            Some(format!("{}: {why}", text(c, "name")?))
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(if broken.is_empty() {
        Check::new(
            "connectors",
            CheckStatus::Ok,
            format!("no errors in {}", items.len()),
        )
    } else {
        Check::new("connectors", CheckStatus::Warn, broken.join("; "))
            .fix("see the Connectors page; an expired sign-in: capi connector login <name>")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trust(projects: &Value) -> (tempfile::TempDir, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let ws = std::fs::canonicalize(dir.path()).unwrap().join("repos");
        std::fs::create_dir_all(&ws).unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, serde_json::to_vec(projects).unwrap()).unwrap();
        let ws = ws.display().to_string();
        (dir, file, ws)
    }

    #[test]
    fn an_old_claude_is_flagged_and_an_unknown_version_is_not() {
        let status = |said: &str| claude_version_check("/bin/claude", said).status;
        assert_eq!(status("1.0.3 (Claude Code)"), CheckStatus::Warn);
        assert_eq!(status("2.1.99 (Claude Code)"), CheckStatus::Warn);
        assert_eq!(status("2.1.346 (Claude Code)"), CheckStatus::Ok);
        assert_eq!(status("2.2.0"), CheckStatus::Ok);
        assert_eq!(status("dev build"), CheckStatus::Ok);
    }

    #[test]
    fn a_config_that_is_not_json_is_a_problem() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(config_check(d.path()), None);
        let write = |s: &str| std::fs::write(d.path().join("config.json"), s).unwrap();
        write(r#"{"agents":{}}"#);
        assert_eq!(config_check(d.path()), None);
        for broken in [r#"{"agents":{},}"#, "[]"] {
            write(broken);
            assert_eq!(config_check(d.path()).unwrap().status, CheckStatus::Fail);
        }
        write(r#"{"agents":{"permissionMode":"yolo"}}"#);
        let c = config_check(d.path()).unwrap();
        assert_eq!(c.status, CheckStatus::Fail);
        assert!(c.summary.contains("not one of: auto, acceptEdits"));
        write(r#"{"agnets":{}}"#);
        assert_eq!(config_check(d.path()).unwrap().status, CheckStatus::Warn);
    }

    #[test]
    fn an_untrusted_workspace_warns_with_both_ways_out() {
        let (_d, file, ws) = trust(
            &serde_json::json!({"projects": {"/elsewhere": {"hasTrustDialogAccepted": true}}}),
        );
        let c = workspace_trust_check(&file, Some(&ws)).unwrap();
        assert_eq!(c.status, CheckStatus::Warn);
        let fix = c.fix.unwrap();
        assert!(fix.contains("信任") && fix.contains(&ws), "{fix}");
        // No ~/.claude.json at all: Claude never ran, so nothing is trusted.
        let c = workspace_trust_check(&file.with_file_name("none.json"), Some(&ws)).unwrap();
        assert_eq!(c.status, CheckStatus::Warn);
    }

    #[test]
    fn the_workspace_or_a_parent_trusted_is_ok() {
        let (_d, file, ws) = trust(&serde_json::json!({}));
        for key in [
            ws.clone(),
            Path::new(&ws).parent().unwrap().display().to_string(),
        ] {
            std::fs::write(
                &file,
                serde_json::to_vec(
                    &serde_json::json!({"projects": {key.clone(): {"hasTrustDialogAccepted": true}}}),
                )
                .unwrap(),
            )
            .unwrap();
            let c = workspace_trust_check(&file, Some(&ws)).unwrap();
            assert_eq!(c.status, CheckStatus::Ok, "{key}");
        }
    }

    #[test]
    fn no_workspace_no_check() {
        let (_d, file, _) = trust(&serde_json::json!({}));
        assert!(workspace_trust_check(&file, None).is_none());
        assert!(workspace_trust_check(&file, Some("/no/such/dir")).is_none());
    }

    #[test]
    fn the_path_line_is_for_the_shell_in_use() {
        assert!(path_line(Some("/bin/bash")).ends_with("~/.bashrc"));
        assert!(path_line(Some("/bin/zsh")).ends_with("~/.zshrc"));
        assert!(path_line(None).ends_with("~/.zshrc"));
        assert!(path_line(Some("/usr/bin/fish")).starts_with("fish_add_path"));
    }

    #[test]
    fn the_workspace_fix_is_a_command_for_this_system() {
        let mac = workspace_check(None, true).fix.unwrap();
        assert!(mac.contains("daemon install"), "{mac}");
        let linux = workspace_check(Some("/nope"), false).fix.unwrap();
        assert!(linux.contains("daemon run"), "{linux}");
    }

    #[test]
    fn the_root_directory_is_no_workspace() {
        let c = workspace_check(Some("/"), true);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.fix.unwrap().contains("CAPTAIN_WORKSPACE="));
    }

    #[test]
    fn a_home_too_long_for_the_agents_sockets_fails() {
        let home = |len: usize| PathBuf::from(format!("/{}", "h".repeat(len - 1)));
        assert!(home_length_check(&home(52), true).is_none());
        let c = home_length_check(&home(53), true).unwrap();
        assert_eq!(c.status, CheckStatus::Fail);
        assert!(c.summary.contains("53 bytes long, over 52"), "{c:?}");
        assert!(home_length_check(&home(56), false).is_none());
        assert!(home_length_check(&home(57), false).is_some());
    }

    #[test]
    fn a_proxy_the_daemon_does_not_know_is_a_warning() {
        let env = Env::from_pairs([("https_proxy", "http://me:secret@proxy:1")]);
        let c = proxy_check(&env, "<plist></plist>").unwrap();
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(!format!("{c:?}").contains("secret"));
        let knows = "<key>HTTPS_PROXY</key><string>http://proxy:1</string>";
        assert!(proxy_check(&env, knows).is_none());
        // Not installed under launchd: the daemon has the environment it was started in.
        assert!(proxy_check(&env, "").is_none());
        assert!(proxy_check(&Env::from_pairs([("HOME", "/h")]), "<plist>").is_none());
    }

    #[test]
    fn a_label_of_another_home_does_not_advise_installing() {
        let plist = "<key>CAPTAIN_HOME</key><string>/a/data</string>";
        let c = label_taken_check(Path::new("/b/data"), "x.data", plist).unwrap();
        assert_eq!(c.summary, "x.data is the daemon of /a/data");
        assert!(!c.fix.unwrap().contains("daemon install"));
        assert!(label_taken_check(Path::new("/a/data"), "x.data", plist).is_none());
    }

    #[test]
    fn a_workspace_the_daemon_may_not_read_fails() {
        let e = |said: &str| {
            CaptainError::new(captain_protocol::ErrorCode::Internal, said).with_hint("allow it")
        };
        let c = closed_check(&e("Captain may not read /u/Documents/code")).unwrap();
        assert_eq!(c.status, CheckStatus::Fail);
        assert_eq!(c.fix.as_deref(), Some("allow it"));
        assert!(closed_check(&e("the daemon is not running")).is_none());
    }
}
