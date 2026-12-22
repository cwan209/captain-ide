//! New task (⌘N): what to do, and whether to plan first. Nothing else (Luke 12/22: "太复杂 只要
//! description 和 是否要plan就行"). The words go to Captain as the person's own message; it works out
//! the title, repository and acceptance criteria, and asks in the chat only when it cannot tell.
//! Its answer shows in the Captain panel, so submitting lands on Home.

use crate::{t, tf};

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;

/// The message Captain gets, `None` for an empty description. The first line uses the words its
/// task-sizing skill reads as the person's choice (先做计划 / 直接跑), which also skip the talk
/// it would otherwise start with.
#[must_use]
pub fn message(description: &str, plan: bool) -> Option<String> {
    let text = description.trim();
    if text.is_empty() {
        return None;
    }
    Some(if plan {
        tf!(
            "新任务，先做计划：\n\n{text}",
            "New task, plan first:\n\n{text}"
        )
    } else {
        tf!(
            "新任务，直接跑：\n\n{text}",
            "New task, just do it:\n\n{text}"
        )
    })
}

/// What an empty description says under the box.
#[must_use]
pub fn empty_text() -> &'static str {
    t!("先写要做什么", "Say what to do first")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_says_how_to_start() {
        assert_eq!(
            message(" 导出 CSV\n带表头 ", true).as_deref(),
            Some("新任务，先做计划：\n\n导出 CSV\n带表头")
        );
        assert_eq!(
            message("导出 CSV", false).as_deref(),
            Some("新任务，直接跑：\n\n导出 CSV")
        );
        assert_eq!(message(" \n ", true), None);
    }

    /// The skill decides by these words; rewording one side alone would bring the talk back.
    #[test]
    fn the_task_sizing_skill_knows_the_words() {
        let skill = include_str!("../../../../captain-daemon/src/domains/captain/task_sizing.md");
        for words in ["先做计划", "plan first", "直接跑", "just do it"] {
            assert!(skill.contains(words), "{words}");
        }
    }
}
