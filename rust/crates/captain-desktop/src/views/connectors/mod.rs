//! Connectors page: the MCP connectors the daemon signs in to for the agents, what the TUI's
//! `^b k` page (`captain-cli/src/panel/connectors*`) and `capi connector` do. A sign-in opens in
//! the browser on this Mac; a browser elsewhere lands on an address that is pasted back
//! (`connector.complete`). Tokens never reach the app: `connector.list` carries none.
//!
//! The daemon sends no connector events, so the page reads the list when it opens, after each
//! change, and every few seconds only while a sign-in it started is still pending.

pub mod page;

#[cfg(test)]
mod tests;

use crate::{t, tf};
use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

pub use page::{Act, PENDING_RELOAD, Page, Pending};

/// The roles a connector can be given, in the daemon's order.
pub const ROLES: [&str; 4] = ["captain", "leader", "worker", "verifier"];

/// One `connector.list` item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conn {
    pub name: String,
    pub url: String,
    pub roles: Vec<String>,
    pub auto_approve: Vec<String>,
    pub state: String,
    pub expires_at: Option<String>,
    pub last_error: Option<String>,
}

/// What the row shows. Only `Connected` is a success; the other two need the person (sign in),
/// so the page draws them in the needs-you tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected,
    NeedsLogin,
    Error,
}

impl Conn {
    #[must_use]
    pub fn status(&self) -> Status {
        match self.state.as_str() {
            "connected" => Status::Connected,
            "needs_login" => Status::NeedsLogin,
            _ => Status::Error,
        }
    }

    /// The row's status words; an error carries the daemon's reason (discovery or registration
    /// failure at sign-in, a refresh that was refused).
    #[must_use]
    pub fn status_text(&self) -> String {
        match self.status() {
            Status::Connected => t!("已连接", "Connected").to_owned(),
            Status::NeedsLogin => t!("要登录", "Needs sign-in").to_owned(),
            Status::Error => match self.last_error.as_deref().filter(|e| !e.is_empty()) {
                Some(e) => error_text(e),
                None => t!("出错，重新登录试试", "Error; try signing in again").to_owned(),
            },
        }
    }

    /// What agents may call; anything else is refused by the daemon's proxy. Lookups always run.
    #[must_use]
    pub fn tools_text(&self) -> String {
        if self.auto_approve.is_empty() {
            t!("只能读取", "Reads only").to_owned()
        } else {
            tf!(
                "可以读取，另外允许 {}",
                "Reads, and also {}",
                self.auto_approve.join(", ")
            )
        }
    }

    /// More tools than one line of the row holds at a usual width, so the row offers 全部.
    #[must_use]
    pub fn tools_long(&self) -> bool {
        self.auto_approve.len() > 3 || self.tools_text().chars().count() > 60
    }
}

/// The daemon's reason in the app's words; one it has no words for is shown as it is.
fn error_text(e: &str) -> String {
    if e.starts_with("the sign-in has expired or was revoked") {
        return t!("登录过期或被撤销", "Sign-in expired or revoked").to_owned();
    }
    if e.contains("web port") {
        return t!(
            "后台的网页端口没开，agent 用不了；重启后台再试",
            "The daemon's web port is not open, so agents cannot use it; restart the daemon"
        )
        .to_owned();
    }
    match e.strip_prefix("refresh failed: ") {
        Some(why) => tf!("续登录失败：{why}", "Renewing the sign-in failed: {why}"),
        None => tf!("出错：{e}", "Error: {e}"),
    }
}

/// `connector.list`'s answer, checked against the protocol before it is trusted.
///
/// # Errors
/// An answer the snapshot does not allow.
pub fn parse_list(v: &Value) -> Result<Vec<Conn>, CaptainError> {
    #[derive(Deserialize)]
    struct List {
        items: Vec<Conn>,
    }
    Api::get()?.check_result("connector.list", v)?;
    serde_json::from_value::<List>(v.clone())
        .map(|l| l.items)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("connector.list: {e}")))
}

/// `a, b c` → `[a, b, c]`: the web page's separators (also the Chinese comma), duplicates dropped.
#[must_use]
pub fn tool_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in text
        .split([',', ' ', '，', '\n'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if !out.iter().any(|x| x == t) {
            out.push(t.to_owned());
        }
    }
    out
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
