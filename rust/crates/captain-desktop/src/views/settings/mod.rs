//! Settings page: which AI does what ([`agents`]), and a read-only view of the keys in `~/.captain/config.json` that change how
//! Captain behaves, and a button that opens the file in the editor. The file is the settings
//! (decision 12/14: a config file, not a settings UI); the daemon reads it at each use, so an edit
//! applies without a restart. Read here straight from disk, like `capi`: the app and the daemon
//! share the Mac, and no daemon method serves the file.
//!
//! Values that may hold secrets (MCP server commands, env and headers) are never shown: only
//! names. What the page does not know is listed by name only, for the same reason ([`file`]).

pub mod agents;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod agents_view;
pub mod browser;
pub mod file;
mod keys;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use self::file::Line;
use crate::{t, tf};
use captain_client::settings::{Problem, problems};
use serde_json::{Map, Value};

/// One line of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Where it is in the file, e.g. `git.pullRequest`.
    pub key: &'static str,
    /// The heading it stands under.
    pub group: &'static str,
    pub label: &'static str,
    /// What it does, in one line.
    pub note: &'static str,
    pub value: String,
    /// Not in the file: the daemon's default applies, drawn quieter.
    pub default: bool,
    /// What to write in the file to set it: the default where the file can say it, else an example.
    pub example: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub path: PathBuf,
    pub exists: bool,
    pub rows: Vec<Row>,
    /// The file as the page draws it beside the rows.
    pub lines: Vec<Line>,
    /// What the daemon ignores in the file, and what it does instead.
    pub problem: Option<String>,
}

/// `config.json` in the Captain home (`Env::captain_home`).
#[must_use]
pub fn config_path(captain_home: &Path) -> PathBuf {
    captain_home.join("config.json")
}

impl Settings {
    #[must_use]
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse(path, &raw),
            Err(_) => Self::from_object(path, false, &Map::new()),
        }
    }

    #[must_use]
    pub fn parse(path: &Path, raw: &str) -> Self {
        match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(obj)) => Self::from_object(path, true, &obj),
            _ => Self::from_object(path, true, &Map::new()),
        }
        .with_problems(&problems(raw))
    }

    /// Says what the daemon ignores. When it cannot read `agents` it runs them in the stricter way,
    /// not the default one, so those rows show that.
    fn with_problems(mut self, found: &[Problem]) -> Self {
        if found.is_empty() {
            return self;
        }
        let mut said: Vec<String> = found.iter().map(problem_text).collect();
        if found.iter().any(Problem::makes_agents_strict) {
            for (key, value) in [
                ("agents.permissionMode", "acceptEdits"),
                ("agents.workerLimits", "sandbox"),
            ] {
                if let Some(r) = self.rows.iter_mut().find(|r| r.key == key) {
                    value.clone_into(&mut r.value);
                }
            }
            said.push(
                t!(
                    "改好之前，agent 按严格的方式运行：acceptEdits、sandbox",
                    "Until it is corrected, agents run in the strict way: acceptEdits, sandbox"
                )
                .to_owned(),
            );
        }
        let mut dropped: Vec<&str> = found.iter().filter_map(Problem::defaults_apply).collect();
        dropped.sort_unstable();
        dropped.dedup();
        if !dropped.is_empty() {
            // What the file says there is not what applies: the row of `headed` said "no" while
            // Chrome went on opening windows.
            let of = |key: &str| key.split('.').next().is_some_and(|s| dropped.contains(&s));
            let defaults = keys::rows();
            for r in self.rows.iter_mut().filter(|r| of(r.key)) {
                if let Some(d) = defaults.iter().find(|d| d.key == r.key) {
                    d.clone_into(r);
                }
            }
            let names = dropped.join(t!("、", ", "));
            said.push(tf!(
                "改好之前，{names} 整段按默认值",
                "Until it is corrected, all of {names} is at its default"
            ));
        }
        if found.iter().any(|p| matches!(p, Problem::Unreadable(_))) {
            self.lines.clear();
        }
        self.problem = Some(said.join("\n"));
        self
    }

    fn from_object(path: &Path, exists: bool, obj: &Map<String, Value>) -> Self {
        let root = Value::Object(obj.clone());
        let mut rows = keys::rows();
        for r in &mut rows {
            let set = match root.pointer(&format!("/{}", r.key.replace('.', "/"))) {
                // Servers by name only: their commands and headers may hold secrets.
                Some(v) if r.key == "mcp.servers" => v
                    .as_object()
                    .filter(|m| !m.is_empty())
                    .map(|m| m.keys().map(String::as_str).collect::<Vec<_>>().join(", ")),
                Some(Value::Object(m)) if r.key == "agents.models" => {
                    (!m.is_empty()).then(|| each_model(m))
                }
                // A custom reply style is a list of rules: say that it is set, not all of it.
                Some(_) if r.key == "replyStyle" => Some(t!("自定义", "custom").to_owned()),
                v => v.map(show),
            };
            if let Some(v) = set {
                r.value = v;
                r.default = false;
            }
        }
        Self {
            path: path.to_owned(),
            exists,
            lines: file::lines(obj, &rows),
            rows,
            problem: None,
        }
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.key == key)
    }

    /// The editor row as it applies (Mac mini 12/21: `CAPTAIN_EDITOR` won while the page showed
    /// config.json): the variable when it is set, else for "auto" the editor found now.
    #[must_use]
    pub fn with_editor_env(mut self, env: &captain_client::Env) -> Self {
        let from_var = env
            .get("CAPTAIN_EDITOR")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(r) = self.rows.iter_mut().find(|r| r.key == "editor") else {
            return self;
        };
        if let Some(v) = from_var {
            r.value = tf!(
                "{v}（来自环境变量 CAPTAIN_EDITOR，优先于 config.json）",
                "{v} (from CAPTAIN_EDITOR, which wins over config.json)"
            );
            r.default = false;
        } else if r.default {
            r.value = captain_client::editor::for_env(env).map_or_else(
                || t!("自动：没找到编辑器", "auto: no editor found").to_owned(),
                |ed| {
                    let name = crate::views::task::editor::shown_name(&ed.label);
                    tf!("自动：现在会用 {name}", "auto: {name} for now")
                },
            );
        }
        self
    }

    /// Whether the daemon starts Chrome with a window (`browser.headed`).
    #[must_use]
    pub fn browser_headed(&self) -> bool {
        self.get("browser.headed")
            .is_none_or(|r| r.default || r.value == t!("是", "Yes"))
    }

    /// Whether finished tasks are read for lessons (`lessons.enabled`).
    #[must_use]
    pub fn lessons_on(&self) -> bool {
        self.get("lessons.enabled")
            .is_none_or(|r| r.default || r.value == t!("是", "Yes"))
    }
}

fn problem_text(p: &Problem) -> String {
    match p {
        Problem::Unreadable(e) => tf!(
            "config.json 读不了（{e}），里面的设置都没有生效",
            "config.json cannot be read ({e}); none of its settings apply"
        ),
        Problem::Unknown(key) => tf!(
            "没有 {key} 这个设置，可能拼错了",
            "There is no setting {key}; a typo?"
        ),
        Problem::Value {
            key,
            value,
            allowed,
        } => {
            let said = |a: &&'static str| match *a {
                "a number" => t!("数字", "a number"),
                "a whole number" => t!("整数", "a whole number"),
                other => other,
            };
            let allowed = allowed.iter().map(said).collect::<Vec<_>>().join(", ");
            tf!(
                "{key} 不能是 {value}，可以是：{allowed}",
                "{key} cannot be {value}, only: {allowed}"
            )
        }
    }
}

/// A value in one short line.
/// `worker: codex, verifier: opus`, with the names the file has.
fn each_model(models: &Map<String, Value>) -> String {
    let each = models
        .iter()
        .map(|(role, m)| format!("{role}: {}", show(m)));
    each.collect::<Vec<_>>().join(", ")
}

fn show(v: &Value) -> String {
    match v {
        Value::Bool(true) => t!("是", "Yes").to_owned(),
        Value::Bool(false) => t!("否", "No").to_owned(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.is_empty() => t!("无", "None").to_owned(),
        Value::Array(a) => a.iter().map(show).collect::<Vec<_>>().join(" ; "),
        Value::Object(m) => tf!("{} 项", "{} items", m.len()),
        other => other.to_string(),
    }
}

/// Makes an empty config when there is none, so the editor has a file to open. `{}` is what a
/// missing file already means to the daemon, so nothing changes until the person edits it.
///
/// # Errors
/// The folder or file cannot be written.
pub fn ensure_file(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, "{}\n")
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
