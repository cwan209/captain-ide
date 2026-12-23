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
/// Stop waiting for a sign-in after this long; the person can start it again.
const PENDING_FOR: Duration = Duration::from_secs(10 * 60);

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
    /// The call in flight, to read its answer.
    sent: Option<Act>,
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
            && items
                .iter()
                .any(|c| c.name == p.name && c.state == "connected")
        {
            self.notice = Some((tf!("{} 已连接", "{} connected", p.name), false));
            self.pending = None;
        }
        self.items = items;
        if self.current().is_none() {
            self.selected = self.items.first().map(|c| c.name.clone());
        }
    }

    /// Whether the list should be read again now.
    #[must_use]
    pub fn wants_reload(&self, last: Instant, now: Instant) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            now.duration_since(p.since) < PENDING_FOR && now.duration_since(last) >= PENDING_RELOAD
        })
    }

    /// What the add form asks for, or a notice saying what is missing.
    pub fn add(&mut self, name: &str, url: &str) -> Option<Act> {
        let missing = match (name.trim().is_empty(), url.trim().is_empty()) {
            (false, false) => {
                return Some(Act::Add {
                    name: sent_name(name),
                    url: sent_url(url),
                });
            }
            (true, true) => t!("名字和地址还没填", "Enter a name and an address first"),
            (true, false) => t!("名字还没填", "Enter a name first"),
            (false, true) => t!("地址还没填", "Enter an address first"),
        };
        self.notice = Some((missing.to_owned(), true));
        None
    }

    /// The call an action needs.
    pub fn act(&mut self, act: Act) -> Call {
        let call = match &act {
            Act::Login(name) => Call::new("connector.login", json!({"name": name})),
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
        };
        self.sent = Some(act);
        call
    }

    /// The answer to the last call. Returns the address to open in the browser on this Mac,
    /// after a sign-in starts. The page reads the list again afterwards either way.
    pub fn answer(&mut self, result: Result<Value, CaptainError>, now: Instant) -> Option<String> {
        let act = self.sent.take()?;
        let r = match result {
            Ok(r) => r,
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
                self.pending = Some(Pending {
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
            Act::ToggleRole(name, _) => {
                let roles = r
                    .pointer("/connector/roles")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                (tf!("{name}：给 {roles}", "{name}: for {roles}"), None)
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

fn fail(act: &Act, e: &CaptainError) -> String {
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
