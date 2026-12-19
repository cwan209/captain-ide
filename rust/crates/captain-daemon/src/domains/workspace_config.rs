//! The sections of `~/.captain/config.json` (§15) the task domains read: `verify`, `git` and
//! `replyStyle`, and `terminal` for the runs domain. Read at each use, so a changed file applies without a restart. Each section is
//! parsed on its own and a bad one is dropped alone (TS `loadAgentConfig`): a typo in one must not
//! switch off the others.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::git::IntegrationMode;
use super::git::worktrees::SetupPlan;
use super::policies::reply_style::ReplyStyleConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyConfig {
    #[serde(default)]
    pub commands: Vec<String>,
    /// A repository's own list, keyed by its directory under the workspace or an absolute path.
    #[serde(default)]
    pub repos: BTreeMap<String, Vec<String>>,
}

/// How a new worktree is prepared (dogfood #346): a repository's own commands, else the lockfile's
/// install with scripts off unless `auto` is false.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupConfig {
    pub auto: Option<bool>,
    /// Keyed like `verify.repos`.
    #[serde(default)]
    pub repos: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestMode {
    #[default]
    Draft,
    Ready,
    Off,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitConfig {
    pub integration: Option<IntegrationMode>,
    pub pull_request: Option<PullRequestMode>,
}

/// §5.3 replay: a live run's screen is saved as a keyframe this often; 0 turns it off.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalConfig {
    pub keyframe_every_min: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct TaskConfig {
    pub verify: VerifyConfig,
    pub git: GitConfig,
    pub reply_style: Option<ReplyStyleConfig>,
    pub terminal: TerminalConfig,
    pub setup: SetupConfig,
    /// One line per problem, for the daemon log.
    pub errors: Vec<String>,
}

fn section<T: DeserializeOwned + Default>(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    errors: &mut Vec<String>,
) -> Option<T> {
    let v = obj.get(key)?;
    match serde_json::from_value(v.clone()) {
        Ok(t) => Some(t),
        Err(e) => {
            errors.push(format!("config.json: ignoring \"{key}\": {e}"));
            None
        }
    }
}

/// `config.json` in `home`; a missing file is an empty config.
#[must_use]
pub fn load(home: &Path) -> TaskConfig {
    let mut out = TaskConfig::default();
    let Ok(raw) = std::fs::read_to_string(home.join("config.json")) else {
        return out;
    };
    let obj = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(o)) => o,
        Ok(_) => {
            out.errors.push("config.json: not a JSON object".into());
            return out;
        }
        Err(e) => {
            out.errors.push(format!("config.json is not JSON: {e}"));
            return out;
        }
    };
    let mut errors = Vec::new();
    out.verify = section(&obj, "verify", &mut errors).unwrap_or_default();
    out.git = section(&obj, "git", &mut errors).unwrap_or_default();
    out.setup = section(&obj, "setup", &mut errors).unwrap_or_default();
    out.reply_style = section(&obj, "replyStyle", &mut errors);
    out.terminal = section(&obj, "terminal", &mut errors).unwrap_or_default();
    // TS bounds it to 0..=1440 minutes and drops the section otherwise.
    if out
        .terminal
        .keyframe_every_min
        .is_some_and(|m| !(0.0..=1440.0).contains(&m))
    {
        errors.push("config.json: ignoring \"terminal\": keyframeEveryMin is not 0..1440".into());
        out.terminal = TerminalConfig::default();
    }
    if let Some(rs) = &out.reply_style
        && let Err(e) = super::policies::reply_style::resolve(Some(rs), false)
    {
        errors.push(format!("config.json: ignoring \"replyStyle\": {e}"));
        out.reply_style = None;
    }
    out.errors = errors;
    out
}

/// The verify commands for one repository: its own list, else the workspace's.
#[must_use]
pub fn verify_commands_for(cfg: &VerifyConfig, workspace: &Path, repo: &Path) -> Vec<String> {
    repo_entry(&cfg.repos, workspace, repo).unwrap_or_else(|| cfg.commands.clone())
}

/// How to prepare a new worktree of `repo`.
#[must_use]
pub fn setup_for(cfg: &SetupConfig, workspace: &Path, repo: &Path) -> SetupPlan {
    SetupPlan {
        commands: repo_entry(&cfg.repos, workspace, repo),
        auto: cfg.auto.unwrap_or(true),
    }
}

fn repo_entry(
    repos: &BTreeMap<String, Vec<String>>,
    workspace: &Path,
    repo: &Path,
) -> Option<Vec<String>> {
    let want = canonical(repo);
    for (key, commands) in repos {
        let dir = if key.starts_with('/') {
            PathBuf::from(key)
        } else {
            workspace.join(key)
        };
        if canonical(&dir) == want {
            return Some(commands.clone());
        }
    }
    None
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The directory Captain works in (§15.1): `CAPTAIN_WORKSPACE`, else where the daemon started.
#[must_use]
pub fn workspace(cfg: &crate::config::DaemonConfig) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    cfg.var("CAPTAIN_WORKSPACE")
        .map_or_else(|| cwd.clone(), |w| cwd.join(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_section_is_dropped_alone() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("config.json"),
            r#"{"verify": {"commands": ["pnpm test"], "repos": {"app": ["cargo test"]}},
                "git": {"pullRequest": "sideways"},
                "replyStyle": {"forbid": [{"pattern": "(", "message": "x"}]},
                "terminal": {"keyframeEveryMin": 2000},
                "mcp": {"servers": {}}}"#,
        )
        .unwrap();
        let c = load(d.path());
        assert_eq!(c.verify.commands, ["pnpm test"]);
        assert!(c.git.pull_request.is_none());
        assert!(c.reply_style.is_none());
        assert!(c.terminal.keyframe_every_min.is_none());
        assert_eq!(c.errors.len(), 3, "{:?}", c.errors);
        std::fs::create_dir(d.path().join("app")).unwrap();
        assert_eq!(
            verify_commands_for(&c.verify, d.path(), &d.path().join("app")),
            ["cargo test"]
        );
        assert_eq!(
            verify_commands_for(&c.verify, d.path(), &d.path().join("other")),
            ["pnpm test"]
        );
        assert!(load(&d.path().join("missing")).errors.is_empty());
        std::fs::write(
            d.path().join("config.json"),
            r#"{"setup": {"auto": false, "repos": {"app": ["make deps"]}}}"#,
        )
        .unwrap();
        let s = load(d.path()).setup;
        let app = setup_for(&s, d.path(), &d.path().join("app"));
        assert_eq!(app.commands.as_deref(), Some(&["make deps".to_owned()][..]));
        assert!(!app.auto);
        assert_eq!(
            setup_for(&s, d.path(), &d.path().join("other")).commands,
            None
        );
    }
}
