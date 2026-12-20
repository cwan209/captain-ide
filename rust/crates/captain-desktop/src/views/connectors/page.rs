//! The page's state and what each action asks of the daemon.

use std::time::{Duration, Instant};

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::{Conn, ROLES, tool_list};
use crate::views::{Call, failed};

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
    /// Removing takes this twice for the same connector (the menu's "要再确认").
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
    /// Armed by a first `Remove`.
    pub armed: Option<String>,
    /// The call in flight, to read its answer.
    sent: Option<Act>,
}

impl Page {
    #[must_use]
    pub fn current(&self) -> Option<&Conn> {
        let name = self.selected.as_deref()?;
        self.items.iter().find(|c| c.name == name)
    }

    /// A fresh list. A pending sign-in that is now connected is said once and dropped.
    pub fn set(&mut self, items: Vec<Conn>) {
        if let Some(p) = &self.pending
            && items
                .iter()
                .any(|c| c.name == p.name && c.state == "connected")
        {
            self.notice = Some((format!("{} 已连接", p.name), false));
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

    /// The call an action needs, or `None` when it needs none yet (a first remove).
    pub fn act(&mut self, act: Act) -> Option<Call> {
        if !matches!(act, Act::Remove(_)) {
            self.armed = None;
        }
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
            Act::Remove(name) => {
                if self.armed.take().as_deref() != Some(name.as_str()) {
                    self.armed = Some(name.clone());
                    self.notice = Some((format!("再按一次移除 {name}（登录也会删掉）"), true));
                    return None;
                }
                Call::new("connector.remove", json!({"name": name})).confirmed()
            }
        };
        self.sent = Some(act);
        Some(call)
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
                let msg = "已在浏览器里打开登录页，登录完这里会自动变成已连接；\
                           在别的设备登录的话，把登录后的地址粘贴回来";
                (msg.to_owned(), Some(url))
            }
            Act::Complete(_) => {
                self.pending = None;
                let name = r.pointer("/connector/name").and_then(Value::as_str);
                (format!("{} 已连接", name.unwrap_or("连接器")), None)
            }
            Act::SetTools(name, text) => {
                let tools = tool_list(&text);
                if tools.is_empty() {
                    (format!("{name}：不允许任何工具"), None)
                } else {
                    (format!("{name}：允许 {}", tools.join(", ")), None)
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
                (format!("{name}：给 {roles}"), None)
            }
            Act::Add { name, .. } => {
                // So the next sign-in is for the one just added.
                self.selected = Some(name.trim().to_owned());
                (format!("已添加 {}，点“登录”", name.trim()), None)
            }
            Act::Remove(name) => (format!("已移除 {name}"), None),
        };
        self.notice = Some((msg, false));
        open
    }
}

fn fail(act: &Act, e: &CaptainError) -> String {
    let label = match act {
        Act::Login(_) => "登录",
        Act::Complete(_) => "完成登录",
        Act::SetTools(..) | Act::ToggleRole(..) => "保存",
        Act::Add { .. } => "添加",
        Act::Remove(_) => "移除",
    };
    failed(label, e)
}
