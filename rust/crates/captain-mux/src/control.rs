//! The mux's control surface: what panels and the CLI use to arrange panes. One request per
//! connection on the server socket (frame `CONTROL`), one reply (`CONTROL_REPLY`), then the
//! server closes it. Tags are the caller's names for panes and windows ("sidebar", "captain",
//! `worker:t_42`); the mux stores them and never interprets them.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::layout::{PaneId, Split, SplitSize};
use crate::proto;

/// A pane by id or by tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Target {
    Id(PaneId),
    Tag(String),
}

/// A window by position (0-based, creation order) or by tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WindowTarget {
    Index(usize),
    Tag(String),
}

/// What to run in a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSpec {
    /// Empty = the user's login shell.
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Added to the server's environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub tag: Option<String>,
    /// `^b %` / `^b "` on this pane split another pane of the window instead (a fixed-width
    /// sidebar). `None` on respawn keeps the pane's setting; on a new pane it means false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_split: Option<bool>,
}

/// A size given by the caller: whole cells, or a percentage of the space being split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Cells(u16),
    Percent(u8),
}

impl Size {
    pub(crate) fn to_split(self) -> SplitSize {
        match self {
            Size::Cells(n) => SplitSize::Cells(n),
            Size::Percent(p) => SplitSize::Ratio(f32::from(p.min(100)) / 100.0),
        }
    }
}

/// A window's initial layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutSpec {
    Pane(PaneSpec),
    Split {
        dir: Split,
        /// Size of `first`; `None` = half.
        #[serde(default)]
        size: Option<Size>,
        first: Box<LayoutSpec>,
        second: Box<LayoutSpec>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    NewWindow {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        tag: Option<String>,
        layout: LayoutSpec,
        /// Switch attached clients to it (default true).
        #[serde(default)]
        select: Option<bool>,
    },
    Split {
        target: Target,
        dir: Split,
        /// Size of the new pane; `None` = half.
        #[serde(default)]
        size: Option<Size>,
        /// Put the new pane left of / above the target.
        #[serde(default)]
        before: bool,
        #[serde(default)]
        pane: PaneSpec,
        /// Move focus to the new pane (default true).
        #[serde(default)]
        focus: Option<bool>,
    },
    Focus {
        target: Target,
    },
    SelectWindow {
        target: WindowTarget,
    },
    List,
    Kill {
        target: Target,
    },
    /// Replaces the program in a pane, keeping its place, size and tag.
    Respawn {
        target: Target,
        pane: PaneSpec,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneInfo {
    pub id: PaneId,
    pub tag: Option<String>,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub focused: bool,
    pub pid: u32,
    /// Put back from a saved layout and still running the placeholder shell: the pane's owner
    /// should respawn its program. Cleared by `respawn`.
    #[serde(default)]
    pub restored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub index: usize,
    pub name: String,
    pub tag: Option<String>,
    pub active: bool,
    pub panes: Vec<PaneInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Reply {
    Ok,
    Pane { id: PaneId },
    Window { index: usize, panes: Vec<PaneId> },
    List { windows: Vec<WindowInfo> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    NotFound,
    Invalid,
    SpawnFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlError {
    pub code: ErrorCode,
    pub message: String,
}

impl ControlError {
    pub(crate) fn not_found(what: impl std::fmt::Display) -> ControlError {
        ControlError {
            code: ErrorCode::NotFound,
            message: format!("no {what}"),
        }
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ControlError {}

pub type Response = Result<Reply, ControlError>;

/// Sends one request to the server at `socket` and waits for its reply.
pub fn request(socket: &Path, req: &Request) -> io::Result<Response> {
    let mut stream = crate::server::connect(socket)?;
    let body = serde_json::to_vec(req).map_err(io::Error::other)?;
    proto::write_frame(&mut stream, proto::CONTROL, &body)?;
    loop {
        let (kind, payload) = proto::read_frame(&mut stream)?;
        if kind == proto::CONTROL_REPLY {
            return serde_json::from_slice(&payload).map_err(io::Error::other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_readable_json() {
        let r = Request::Split {
            target: Target::Tag("captain".into()),
            dir: Split::Horizontal,
            size: Some(Size::Cells(32)),
            before: true,
            pane: PaneSpec {
                argv: vec!["capi".into(), "panel".into(), "sidebar".into()],
                tag: Some("sidebar".into()),
                ..PaneSpec::default()
            },
            focus: Some(false),
        };
        let json = serde_json::to_string(&r).unwrap_or_default();
        assert!(json.contains(r#""op":"split""#), "{json}");
        assert!(json.contains(r#""target":"captain""#), "{json}");
        assert!(json.contains(r#""size":{"cells":32}"#), "{json}");
        let back: Request = serde_json::from_str(&json).unwrap_or(Request::List);
        assert_eq!(back, r);
        let by_id: Request =
            serde_json::from_str(r#"{"op":"focus","target":3}"#).unwrap_or(Request::List);
        assert_eq!(
            by_id,
            Request::Focus {
                target: Target::Id(3)
            }
        );
    }
}
