//! A verifier's log, read by `captain_protocol::agent_log`, in the app's words.

pub use captain_protocol::agent_log::{Item, Log, Step, told};

use crate::{t, tf};

/// How it ended when not well, as a fact and no more: a search that finds nothing ends with 1.
#[must_use]
pub fn trouble(step: &Step) -> Option<String> {
    if step.ok != Some(false) {
        return None;
    }
    let code = step.code().map(|n| tf!("退出码 {n}", "exit code {n}"));
    Some(code.unwrap_or_else(|| t!("出错", "error").to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failure_has_words() {
        let ended = |ok| {
            let mut step = Step::default();
            step.ok = ok;
            step
        };
        assert_eq!(trouble(&ended(Some(false))).as_deref(), Some("出错"));
        assert_eq!(trouble(&ended(Some(true))), None);
        assert_eq!(trouble(&ended(None)), None);
    }
}
