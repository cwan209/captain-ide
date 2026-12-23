//! The comment or reply being typed, kept on disk with every key: its box is closed properly when
//! the page goes, but not when the app quits, and the words were lost (exploratory test 12/23).

use gpui_kit::App;

use super::review::{Draft, Drafts};
use crate::ui::kept;

const COMMENT: &str = "code comment ";

fn comment(task: &str) -> String {
    format!("{COMMENT}{task}")
}

pub(super) fn reply(thread: &str) -> String {
    format!("code reply {thread}")
}

/// The words of the open box; an empty one keeps nothing.
pub(super) fn keep(task: &str, draft: Option<Draft>, cx: &mut App) {
    match draft.and_then(|d| serde_json::to_string(&(task, d)).ok()) {
        Some(text) => kept::put(&comment(task), text, cx),
        None => kept::forget(&comment(task), cx),
    }
}

pub(super) fn keep_reply(thread: &str, text: String, cx: &mut App) {
    if text.is_empty() {
        kept::forget(&reply(thread), cx);
    } else {
        kept::put(&reply(thread), text, cx);
    }
}

/// When the app starts: what was in a box when it ended waits among the comments not sent.
pub fn take_in(cx: &mut App) {
    let left: Vec<(String, Draft)> = kept::under(COMMENT, cx)
        .filter_map(|text| serde_json::from_str(text).ok())
        .collect();
    for (task, draft) in left {
        cx.default_global::<Drafts>().put(&task, draft);
        kept::forget(&comment(&task), cx);
    }
}
