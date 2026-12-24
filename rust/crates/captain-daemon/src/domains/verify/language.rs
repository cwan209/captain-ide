//! A section of the verifier's brief listing Chinese the task added to a repository that does not
//! write in Chinese (dogfood #305): the prompt alone did not keep it out, so the verifier is shown
//! the lines instead of having to notice them.

use std::path::Path;

use crate::domains::git::{RepoWrites, Worktrees};

/// Lines shown at most: enough to act on, short enough for a brief.
const MAX_LINES: usize = 12;

pub async fn language_section(wt: &Worktrees, task_id: &str, cwd: &str, base: &str) -> String {
    if wt.repo_writes(task_id).await != Some(RepoWrites::NoChinese) {
        return String::new();
    }
    let found = wt.chinese_added(Path::new(cwd), base, MAX_LINES).await;
    if found.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = found.iter().map(|l| format!("- {l}")).collect();
    format!(
        "## Repository language\n\nThis repository does not write in Chinese (its commit history shows it), but this task added Chinese to it:\n{}\n\nChinese is right where the task is about it: text a criterion, the brief or the person asks to be Chinese, and what follows from that (an example of that output in the README or in `--help`, the expected text in a test, sample data). Say nothing about those lines. Any other Chinese in files (comments, docs, strings) breaks the repository's conventions: name those lines in the summary and return at most partial. Commit subjects cannot be changed once pushed: only note them.",
        lines.join("\n")
    )
}
