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
const KEYS: [(&str, &str, &str); 13] = [
    ("agents.permissionMode", "agent 权限模式", "auto"),
    ("agents.loadUserSettings", "读你的 Claude 全局设置", "否"),
    ("git.integration", "子任务分支", "tree（从父任务分支切）"),
    ("git.pullRequest", "PR", "draft"),
    ("verify.commands", "验证命令", "无"),
    ("setup.auto", "自动装 worktree 依赖", "是"),
    ("browser.headed", "浏览器显示窗口", "否（后台跑）"),
    ("browser.maxRunning", "同时开几个 Chrome", "3"),
    ("browser.idleMinutes", "Chrome 空闲几分钟关", "10"),
    ("trials.dailyBudgetUsd", "试验每日预算 $", "30"),
    ("trials.agentMaxBudgetUsd", "单个试验 agent 上限 $", "5"),
    (
        "terminal.keyframeEveryMin",
        "回放关键帧间隔（分钟）",
        "daemon 默认",
    ),
    ("replyStyle", "回复风格检查", "默认规则"),
];

/// Sections the page shows (or names, for `mcp`); any other top-level key goes to `other`.
const KNOWN: [&str; 9] = [
    "agents",
    "browser",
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
                Some("config.json 不是一个 JSON 对象，全部用默认值".to_owned()),
            ),
            Err(e) => Self::from_object(
                path,
                true,
                &Map::new(),
                Some(format!("config.json 不是合法 JSON（{e}），全部用默认值")),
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
        let mut rows: Vec<Row> = KEYS
            .iter()
            .map(|(key, label, default)| {
                let ptr = format!("/{}", key.replace('.', "/"));
                match root.pointer(&ptr) {
                    // A custom reply style is a list of rules: say that it is set, not all of it.
                    Some(_) if *key == "replyStyle" => row(key, label, "自定义".to_owned(), false),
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
            row("mcp.servers", "额外的 MCP 服务器", "无".to_owned(), true)
        } else {
            row(
                "mcp.servers",
                "额外的 MCP 服务器",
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

    /// Whether the daemon starts Chrome with a window (`browser.headed`).
    #[must_use]
    pub fn browser_headed(&self) -> bool {
        self.get("browser.headed")
            .is_some_and(|r| !r.default && r.value == "是")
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
        Value::Bool(true) => "是".to_owned(),
        Value::Bool(false) => "否".to_owned(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.is_empty() => "无".to_owned(),
        Value::Array(a) => a.iter().map(show).collect::<Vec<_>>().join(" ; "),
        Value::Object(m) => format!("{} 项", m.len()),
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
