//! A daemon call a page wants made. Pages decide calls here, platform-free; the store (line F)
//! makes them, so page logic is tested without a daemon.

use crate::tf;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub params: Value,
    /// The person already confirmed a destructive call in the page (the daemon's `--yes`).
    pub confirmed: bool,
}

impl Call {
    #[must_use]
    pub const fn new(method: &'static str, params: Value) -> Self {
        Self {
            method,
            params,
            confirmed: false,
        }
    }

    #[must_use]
    pub const fn confirmed(mut self) -> Self {
        self.confirmed = true;
        self
    }
}

/// A failed call in one line for the page: what was being done and why it did not work, in the
/// person's words where there are any (TUI #264), else the daemon's message and hint.
#[must_use]
pub fn failed(label: &str, e: &captain_protocol::CaptainError) -> String {
    // 「发给 Captain 失败」: a Latin word keeps its space before the Chinese one.
    let latin = label.ends_with(|c: char| c.is_ascii_alphanumeric());
    let label = if latin && !crate::ui::language::english() {
        format!("{label} ")
    } else {
        label.to_owned()
    };
    // A reworded reason says what to do itself; the daemon's hint would add its English again.
    if let Some(why) = super::problem::known(e) {
        return tf!("{label}失败：{why}", "{label} failed: {why}");
    }
    // A hint that names a `capi` command or flag tells an agent what to type; on a page it only
    // buries what went wrong.
    let hint = e.body.hint.as_deref();
    match hint.filter(|h| !h.contains("capi ") && !h.contains("--")) {
        Some(h) => tf!(
            "{label}失败：{}（{h}）",
            "{label} failed: {} ({h})",
            e.body.message
        ),
        None => tf!("{label}失败：{}", "{label} failed: {}", e.body.message),
    }
}

#[cfg(test)]
mod tests {
    use captain_protocol::{CaptainError, ErrorCode};

    use super::failed;

    #[test]
    fn a_failure_keeps_a_hint_for_the_person_and_drops_a_command_for_agents() {
        let e = |hint: &str| CaptainError::new(ErrorCode::Conflict, "x is busy").with_hint(hint);
        assert_eq!(
            failed("归档", &e("stop it first")),
            "归档失败：x is busy（stop it first）"
        );
        assert_eq!(
            failed("归档", &e("capi run stop r_1 --yes")),
            "归档失败：x is busy"
        );
        assert_eq!(failed("归档", &e("pass --force")), "归档失败：x is busy");
        assert_eq!(
            failed("发给 Captain", &e("pass --force")),
            "发给 Captain 失败：x is busy"
        );
    }
}
