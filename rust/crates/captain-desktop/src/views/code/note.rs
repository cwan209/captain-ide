//! The line above the code tab's file list: the daemon's own words, in the person's language.

use super::model::DiffResult;
use crate::{t, tf};

/// The daemon's words for a task sent back after its merge (`code/service/landed.rs`).
const SINCE_MERGE: &str = "merged before: only what changed since then is shown";
/// And for files a finished task leaves uncommitted, named after it (`code/service/not_in_result.rs`).
const NOT_IN_RESULT: &str =
    "changed in the task's folder but not committed, so not in the result: ";

/// The diff's own note, and whether files are missing from the list.
pub(super) fn diff_note(d: &DiffResult) -> Option<String> {
    let mut lines: Vec<String> = d.note.iter().flat_map(|n| n.lines()).map(said).collect();
    if d.truncated {
        lines.push(
            t!(
                "新文件太多，没有全部列出来",
                "Too many new files: not all of them are listed"
            )
            .to_owned(),
        );
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn said(line: &str) -> String {
    if line == SINCE_MERGE {
        return t!(
            "之前已经合并过一次，这里只有合并之后的改动",
            "Merged before: only what changed since then is shown"
        )
        .to_owned();
    }
    match line.strip_prefix(NOT_IN_RESULT) {
        Some(files) => tf!(
            "任务目录里还有没提交的改动，不在结果里：{files}",
            "Changed in the task's folder but not committed, so not in the result: {files}"
        ),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemons_notes_are_shown_in_the_persons_language() {
        let note = |note: Option<String>, truncated| {
            diff_note(&DiffResult {
                truncated,
                note,
                ..DiffResult::default()
            })
        };
        assert_eq!(note(None, false), None);
        let both = note(
            Some(format!("{SINCE_MERGE}\n{NOT_IN_RESULT}a.txt, b.txt")),
            true,
        );
        assert_eq!(
            both.as_deref(),
            Some(
                "之前已经合并过一次，这里只有合并之后的改动\n任务目录里还有没提交的改动，不在结果里：a.txt, b.txt\n新文件太多，没有全部列出来"
            )
        );
        assert_eq!(note(Some("else".into()), false).as_deref(), Some("else"));
    }

    #[test]
    fn the_words_are_the_daemons() {
        let daemon =
            include_str!("../../../../captain-daemon/src/domains/code/service/not_in_result.rs");
        assert!(daemon.contains(NOT_IN_RESULT));
    }
}
