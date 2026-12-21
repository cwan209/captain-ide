//! Settings page: a read-only view of the keys in `~/.captain/config.json` that change how
//! Captain behaves, and a button that opens the file in the editor. The file is the settings
//! (decision 12/14: a config file, not a settings UI); the daemon reads it at each use, so an edit
//! applies without a restart. Read here straight from disk, like `capi`: the app and the daemon
//! share the Mac, and no daemon method serves the file.
//!
//! Values that may hold secrets (MCP server commands, env and headers) are never shown: only
//! names. Sections the page does not know are listed by name only, for the same reason.

pub mod browser;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::{t, tf};
use serde_json::{Map, Value};

/// One line of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Where it is in the file, e.g. `git.pullRequest`.
    pub key: &'static str,
    pub label: &'static str,
    pub value: String,
    /// Not in the file: the daemon's default applies, drawn quieter.
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub path: PathBuf,
    pub exists: bool,
    pub rows: Vec<Row>,
    /// Sections in the file the page does not show, by name.
    pub other: Vec<String>,
    /// The file is there but is not a JSON object: the daemon then uses defaults for everything.
    pub problem: Option<String>,
}

/// `(key, label, default)`, in page order. Defaults mirror the daemon's
/// (`workspace_config.rs`, `browser/mod.rs`, `runs/agent_setup.rs`, `trials/budget.rs`).
/// A function, not a const: the labels follow the app's language.
fn keys() -> [(&'static str, &'static str, &'static str); 15] {
    [
        (
            "agents.permissionMode",
            t!("agent 权限模式", "Agent permission mode"),
            "auto",
        ),
        (
            "agents.loadUserSettings",
            t!(
                "读你的 Claude 设置和 skills",
                "Your Claude settings and skills"
            ),
            t!("是", "Yes"),
        ),
        (
            "agents.userMcp",
            t!("用你的 MCP 和连接器", "Use your MCP servers and connectors"),
            t!("是", "Yes"),
        ),
        (
            "git.integration",
            t!("子任务分支", "Subtask branches"),
            t!(
                "tree（从父任务分支切）",
                "tree (branch off the parent task)"
            ),
        ),
        ("git.pullRequest", "PR", "draft"),
        (
            "verify.commands",
            t!("验证命令", "Verify commands"),
            t!("无", "None"),
        ),
        (
            "setup.auto",
            t!("自动装 worktree 依赖", "Install worktree dependencies"),
            t!("是", "Yes"),
        ),
        (
            "browser.headed",
            t!("浏览器显示窗口", "Show browser window"),
            t!("是（显示窗口）", "Yes (shows a window)"),
        ),
        (
            "browser.maxRunning",
            t!("同时开几个 Chrome", "Chrome windows at once"),
            "3",
        ),
        (
            "browser.idleMinutes",
            t!("Chrome 空闲几分钟关", "Close idle Chrome after (min)"),
            "10",
        ),
        (
            "trials.dailyBudgetUsd",
            t!("评测每日预算 $", "Eval daily budget $"),
            "30",
        ),
        // Not a per-variant cap (that is the budget split across variants): the most an eval an
        // agent (a leader) starts may cost before it becomes an ask for the person (TECH_DESIGN §21).
        (
            "trials.agentMaxBudgetUsd",
            t!("agent 不问你就能开的评测 $", "Agent evals unasked, max $"),
            "5",
        ),
        (
            "editor",
            t!("打开代码用的编辑器", "Editor for task code"),
            t!(
                "自动（Cursor、Zed、VS Code、JetBrains… 找到的第一个）",
                "auto (first found: Cursor, Zed, VS Code, JetBrains…)"
            ),
        ),
        (
            "terminal.keyframeEveryMin",
            t!("回放关键帧间隔（分钟）", "Replay keyframe interval (min)"),
            t!("daemon 默认", "daemon default"),
        ),
        (
            "replyStyle",
            t!("回复风格检查", "Reply style check"),
            t!("默认规则", "default rules"),
        ),
    ]
}

/// Sections the page shows (or names, for `mcp`); any other top-level key goes to `other`.
const KNOWN: [&str; 10] = [
    "agents",
    "browser",
    "editor",
    "git",
    "mcp",
    "replyStyle",
    "setup",
    "terminal",
    "trials",
    "verify",
];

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
            Err(_) => Self::from_object(path, false, &Map::new(), None),
        }
    }

    #[must_use]
    pub fn parse(path: &Path, raw: &str) -> Self {
        match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(obj)) => Self::from_object(path, true, &obj, None),
            Ok(_) => Self::from_object(
                path,
                true,
                &Map::new(),
                Some(
                    t!(
                        "config.json 不是一个 JSON 对象，全部用默认值",
                        "config.json is not a JSON object; using defaults for everything"
                    )
                    .to_owned(),
                ),
            ),
            Err(e) => Self::from_object(
                path,
                true,
                &Map::new(),
                Some(tf!(
                    "config.json 不是合法 JSON（{e}），全部用默认值",
                    "config.json is not valid JSON ({e}); using defaults for everything"
                )),
            ),
        }
    }

    fn from_object(
        path: &Path,
        exists: bool,
        obj: &Map<String, Value>,
        problem: Option<String>,
    ) -> Self {
        let root = Value::Object(obj.clone());
        let mut rows: Vec<Row> = keys()
            .iter()
            .map(|(key, label, default)| {
                let ptr = format!("/{}", key.replace('.', "/"));
                match root.pointer(&ptr) {
                    // A custom reply style is a list of rules: say that it is set, not all of it.
                    Some(_) if *key == "replyStyle" => {
                        row(key, label, t!("自定义", "custom").to_owned(), false)
                    }
                    Some(v) => row(key, label, show(v), false),
                    None => row(key, label, (*default).to_owned(), true),
                }
            })
            .collect();
        let servers: Vec<&str> = root
            .pointer("/mcp/servers")
            .and_then(Value::as_object)
            .map(|m| m.keys().map(String::as_str).collect())
            .unwrap_or_default();
        rows.push(if servers.is_empty() {
            row(
                "mcp.servers",
                t!("额外的 MCP 服务器", "Extra MCP servers"),
                t!("无", "None").to_owned(),
                true,
            )
        } else {
            row(
                "mcp.servers",
                t!("额外的 MCP 服务器", "Extra MCP servers"),
                servers.join(", "),
                false,
            )
        });
        let other = obj
            .keys()
            .filter(|k| !KNOWN.contains(&k.as_str()))
            .cloned()
            .collect();
        Self {
            path: path.to_owned(),
            exists,
            rows,
            other,
            problem,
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
}

fn row(key: &'static str, label: &'static str, value: String, default: bool) -> Row {
    Row {
        key,
        label,
        value,
        default,
    }
}

/// A value in one short line.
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

/// Opens the file in the default text editor (macOS `open -t`). No shell: the path is one
/// argument. Returns whether it opened.
#[must_use]
pub fn open_in_editor(path: &Path) -> bool {
    if !cfg!(target_os = "macos") || ensure_file(path).is_err() {
        return false;
    }
    std::process::Command::new("open")
        .arg("-t")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.code() == Some(0))
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
