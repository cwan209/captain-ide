//! The page's state and what each action asks of the daemon.

use std::time::{Duration, Instant};

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::{Conn, ROLES, tool_list};
use crate::views::{Call, failed};
use crate::{t, tf};

/// How often the list is read while a sign-in started here is pending: it finishes in the
/// browser, and no event says so.
pub const PENDING_RELOAD: Duration = Duration::from_secs(2);
/// How often it is read while the page is in view: a sign-in ends, or the CLI changes a role,
/// with no event. A click on an old list undoes such a change (12/23).
pub const SHOWN_RELOAD: Duration = Duration::from_secs(5);
/// Stop waiting for a sign-in after this long; the person can start it again.
const PENDING_FOR: Duration = Duration::from_secs(10 * 60);

fn connected(name: &str) -> String {
    tf!("{name} 已连接", "{name} connected")
}

/// What the person asked for, from a button, a menu item or its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Login(String),
    /// The address a browser on another device landed on after signing in.
    Complete(String),
    /// Comma, space or newline separated; empty = no tools at all.
    SetTools(String, String),
    ToggleRole(String, &'static str),
    Add {
        name: String,
        url: String,
    },
    /// Sent confirmed: the page's menu item asks "确定要移除？" first (`ui::menu` confirm), as
    /// the TUI's second `D` does.
    Remove(String),
}

/// A sign-in started here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub name: String,
    /// Shown with a copy button, for a browser on another device.
    pub url: String,
    since: Instant,
    /// The connector, if it was connected at the start: the same expiry still means the person
    /// has not signed in again yet.
    had: Option<Conn>,
}

#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Conn>,
    /// By name, so a reload that reorders the list keeps the selection.
    pub selected: Option<String>,
    pub pending: Option<Pending>,
    /// The last outcome; `true` = it failed.
    pub notice: Option<(String, bool)>,
    /// The row whose whole allow-list is shown; the others show one line.
    pub tools_open: Option<String>,
    /// The name and address just added, until the form has let go of them.
    pub added: Option<(String, String)>,
    /// What is wrong with the add form. Shown under it: above, it pushed the form down.
    pub add_error: Option<String>,
}

impl Page {
    #[must_use]
    pub fn current(&self) -> Option<&Conn> {
        let name = self.selected.as_deref()?;
        self.items.iter().find(|c| c.name == name)
    }

    /// Shows `name`'s whole allow-list, or folds it back; one row open at a time.
    pub fn toggle_tools(&mut self, name: &str) {
        self.tools_open = if self.tools_open.as_deref() == Some(name) {
            None
        } else {
            Some(name.to_owned())
        };
    }

    /// A fresh list. A pending sign-in that is now connected is said once and dropped.
    pub fn set(&mut self, items: Vec<Conn>) {
        if let Some(p) = &self.pending
            && items.iter().any(|c| {
                c.name == p.name
                    && c.state == "connected"
                    && p.had
                        .as_ref()
                        .is_none_or(|had| had.expires_at != c.expires_at)
            })
        {
            self.notice = Some((connected(&p.name), false));
            self.pending = None;
        }
        // Said a while ago, and over since: the row next to it says so.
        self.notice.take_if(|(said, _)| {
            let over = |c: &Conn| c.state != "connected" && *said == connected(&c.name);
            items.iter().any(over)
        });
        self.items = items;
        if self.current().is_none() {
            self.selected = self.items.first().map(|c| c.name.clone());
        }
    }

    /// Whether the list should be read again now.
    #[must_use]
    pub fn wants_reload(&self, shown: bool, last: Instant, now: Instant) -> bool {
        let since = now.duration_since(last);
        shown && since >= SHOWN_RELOAD
            || self.pending.as_ref().is_some_and(|p| {
                now.duration_since(p.since) < PENDING_FOR && since >= PENDING_RELOAD
            })
    }

    /// What the add form asks for, or what is wrong with it.
    pub fn add(&mut self, name: &str, url: &str) -> Option<Act> {
        let (name, url) = (sent_name(name), sent_url(url));
        self.add_error = self.wrong(&name, &url);
        self.add_error.is_none().then_some(Act::Add { name, url })
    }

    /// The daemon's own rules, said before it has to refuse.
    fn wrong(&self, name: &str, url: &str) -> Option<String> {
        let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        let why = match (name.is_empty(), url.is_empty()) {
            (true, true) => t!("名字和地址还没填", "Enter a name and an address first").into(),
            (true, false) => t!("名字还没填", "Enter a name first").into(),
            (false, true) => t!("地址还没填", "Enter an address first").into(),
            _ if name.len() > 32
                || !name.starts_with(|c: char| c.is_ascii_lowercase())
                || !name.chars().all(fits) =>
            {
                t!(
                    "名字只能用小写字母、数字和 -，字母开头，最多 32 个，比如 jira-cloud",
                    "A name takes lowercase letters, digits and -, starts with a letter and has at most 32, e.g. jira-cloud"
                )
                .into()
            }
            _ if self.items.iter().any(|c| c.name == name) => tf!(
                "已经有叫 {name} 的连接器了，换个名字",
                "There is a connector named {name} already; choose another name"
            ),
            _ if !url.starts_with("https://") => t!(
                "地址要以 https:// 开头",
                "The address has to start with https://"
            )
            .into(),
            _ => return None,
        };
        Some(why)
    }

    /// The call an action needs.
    pub fn act(&mut self, act: &Act) -> Call {
        self.add_error = None;
        match act {
            Act::Login(name) => {
                // Finding out where to sign in takes seconds the first time.
                let said = tf!(
                    "正在打开 {name} 的登录页…",
                    "Opening the sign-in page of {name}…"
                );
                self.notice = Some((said, false));
                Call::new("connector.login", json!({"name": name}))
            }
            Act::Complete(url) => Call::new("connector.complete", json!({"url": url.trim()})),
            Act::SetTools(name, text) => Call::new(
                "connector.set",
                json!({"name": name, "autoApprove": tool_list(text)}),
            ),
            Act::ToggleRole(name, role) => {
                let has = self
                    .items
                    .iter()
                    .find(|c| c.name == *name)
                    .map(|c| c.roles.clone())
                    .unwrap_or_default();
                let roles: Vec<&str> = ROLES
                    .iter()
                    .copied()
                    .filter(|r| (r == role) != has.iter().any(|x| x == r))
                    .collect();
                Call::new("connector.set", json!({"name": name, "roles": roles}))
            }
            Act::Add { name, url } => Call::new(
                "connector.add",
                json!({"name": name.trim(), "url": url.trim()}),
            ),
            Act::Remove(name) => Call::new("connector.remove", json!({"name": name})).confirmed(),
        }
    }

    /// The answer to `act`'s call; others may be under way. Returns the address to open in the browser on this Mac,
    /// after a sign-in starts. The page reads the list again afterwards either way.
    pub fn answer(
        &mut self,
        act: Act,
        result: Result<Value, CaptainError>,
        now: Instant,
    ) -> Option<String> {
        let r = match result {
            Ok(r) => r,
            Err(e) if matches!(act, Act::Add { .. }) => {
                self.add_error = Some(fail(&act, &e));
                return None;
            }
            Err(e) => {
                self.notice = Some((fail(&act, &e), true));
                return None;
            }
        };
        let (msg, open) = match act {
            Act::Login(name) => {
                let url = r
                    .get("authorizeUrl")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let had = |c: &&Conn| c.name == name && c.state == "connected";
                self.pending = Some(Pending {
                    had: self.items.iter().find(had).cloned(),
                    name,
                    url: url.clone(),
                    since: now,
                });
                let msg = t!(
                    "已在浏览器里打开登录页，登录完这里会自动变成已连接；\
                     在别的设备登录的话，把登录后的地址粘贴回来",
                    "Opened the sign-in page in the browser; this turns connected by itself once \
                     you sign in. If you sign in on another device, paste the address you land on \
                     back here"
                );
                (msg.to_owned(), Some(url))
            }
            Act::Complete(_) => {
                self.pending = None;
                let name = r.pointer("/connector/name").and_then(Value::as_str);
                (
                    tf!(
                        "{} 已连接",
                        "{} connected",
                        name.unwrap_or(t!("连接器", "Connector"))
                    ),
                    None,
                )
            }
            Act::SetTools(name, text) => {
                let tools = tool_list(&text);
                if tools.is_empty() {
                    (tf!("{name}：只能读取", "{name}: reads only"), None)
                } else {
                    (
                        tf!("{name}：允许 {}", "{name}: allows {}", tools.join(", ")),
                        None,
                    )
                }
            }
            Act::ToggleRole(name, role) => {
                let roles: Vec<&str> = r
                    .pointer("/connector/roles")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                (given(&name, role, &roles), None)
            }
            Act::Add { name, url } => {
                // So the next sign-in is for the one just added.
                self.selected = Some(name.trim().to_owned());
                let said = tf!(
                    "已添加 {}，点“登录”",
                    "Added {}; click “Sign in”",
                    name.trim()
                );
                self.added = Some((name, url));
                (said, None)
            }
            Act::Remove(name) => (tf!("已移除 {name}", "Removed {name}"), None),
        };
        self.notice = Some((msg, false));
        open
    }
}

/// Who has `name` after `role` was switched. Claude reads its connectors once, when it
/// starts: Captain, and an agent at rest, starts again for a new one with the person's next message.
fn given(name: &str, role: &str, roles: &[&str]) -> String {
    let list = roles.join(", ");
    if roles.is_empty() {
        tf!(
            "{name}：现在没有 agent 能用",
            "{name}: no agent can use it now"
        )
    } else if role != "captain" && roles.contains(&role) {
        tf!(
            "{name}：给 {list}。正在跑的 {role} 停下后，你再给它发消息时才用得上",
            "{name}: for {list}. A {role} already running gets it with your next message once it has stopped working"
        )
    } else {
        tf!("{name}：给 {list}", "{name}: for {list}")
    }
}

fn fail(act: &Act, e: &CaptainError) -> String {
    let fits = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if let Act::SetTools(_, text) = act
        && let Some(bad) = tool_list(text)
            .iter()
            .find(|tool| tool.len() > 64 || !tool.chars().all(fits))
    {
        return tf!(
            "没保存：工具名只能用字母、数字、_ 和 -，最多 64 个，“{bad}”不行",
            "Not saved: a tool's name takes letters, digits, _ and -, at most 64; “{bad}” does not fit"
        );
    }
    let label = match act {
        Act::Login(_) => t!("登录", "Sign in"),
        Act::Complete(_) => t!("完成登录", "Finish sign-in"),
        Act::SetTools(..) | Act::ToggleRole(..) => t!("保存", "Save"),
        Act::Add { .. } => t!("添加", "Add"),
        Act::Remove(_) => t!("移除", "Remove"),
    };
    failed(label, e)
}

/// People write "Atlassian"; a connector's name is in small letters.
#[must_use]
pub fn sent_name(typed: &str) -> String {
    typed.trim().to_lowercase()
}

/// People leave out the `https://`.
#[must_use]
pub fn sent_url(typed: &str) -> String {
    let url = typed.trim();
    if url.is_empty() || url.contains("://") {
        return url.to_owned();
    }
    format!("https://{url}")
}
