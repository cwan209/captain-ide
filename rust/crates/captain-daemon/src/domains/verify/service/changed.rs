//! The worktree changed while it was being verified. The verifier must not change what it checks, so
//! such a verdict never counts; but the person may have made the change (exploratory G2, 12/22), so
//! nothing of it is lost and they are told.

use captain_core::domains::tasks::LogParams;
use captain_core::{AskKind, CreateAskParams};
use captain_protocol::CaptainError;

use super::Verify;
use crate::domains::git::worktrees::{Kept, TaskPlace, Undo};
use crate::run_control::short_id;

const NAMED_FILES: usize = 5;

/// The changed files, the first few by name.
fn names(files: &[String]) -> String {
    let first = files
        .iter()
        .take(NAMED_FILES)
        .map(|f| format!("`{f}`"))
        .collect::<Vec<_>>()
        .join(", ");
    match files.len().checked_sub(NAMED_FILES) {
        None | Some(0) => first,
        Some(more) => format!("{first} and {more} more"),
    }
}

impl Verify {
    /// An error counts as not undone: the person decides, with the change still in place.
    pub(super) async fn undo(&self, task_id: &str, place: &TaskPlace, before: &str) -> Undo {
        match self.worktrees.undo(place, task_id, before).await {
            Ok(undo) => {
                tracing::warn!(
                    task = task_id,
                    undone = undo.done,
                    "the worktree changed while it was being verified"
                );
                undo
            }
            Err(err) => {
                tracing::warn!(task = task_id, error = %err, "could not undo a change made during a check");
                Undo::default()
            }
        }
    }

    /// A card, not only a note: the task goes on and may land without the change. It is an event,
    /// so it stays when the task finishes.
    pub(super) fn tell_undone(&self, task_id: &str, kept: &Kept) -> Result<(), CaptainError> {
        let (files, branch) = (names(&kept.files), &kept.branch);
        let text = format!(
            "{files} changed while the task was being verified. Quoll cannot tell whether you or the verifier did it, so it is checking the task again without the change and kept it on branch {branch}. If it is yours: `git show {branch}` shows it, `git cherry-pick {branch}` brings it back."
        );
        let log = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: text.clone(),
        };
        let ask = CreateAskParams {
            body: format!("Task {}: {text}", short_id(task_id)),
            task_id: Some(task_id.to_owned()),
            kind: Some(AskKind::Event),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store.command_as("system", |c, ctx| {
            c.task_log(ctx, &log)?;
            c.ask_create(ctx, &ask)
        })?;
        Ok(())
    }

    /// The change could not be undone, or it happened again: the verdict counts for nothing and the
    /// person decides.
    pub(super) fn void(
        &self,
        task_id: &str,
        place: &TaskPlace,
        kept: Option<&Kept>,
    ) -> Result<(), CaptainError> {
        let id = short_id(task_id);
        let what = kept.map_or_else(
            || "Nothing there was undone.".to_owned(),
            |k| {
                format!(
                    "Quoll could not put it all back; {} as changed are on branch {}.",
                    names(&k.files),
                    k.branch
                )
            },
        );
        if let TaskPlace::Plain { path, .. } = place {
            return self.stuck(
                task_id,
                format!(
                    "The files of {id} changed while it was being verified, so the verdict is void. {what} You, the verifier or the worker changed them: look at the newest files in {path} (it has no git), undo what should not be there, and verify again (`capi task verify {id}`); what you leave is checked with the task."
                ),
            );
        }
        self.stuck(
            task_id,
            format!(
                "The worktree of {id} changed while it was being verified (its HEAD or files differ from when the check started), so the verdict is void. {what} You, the verifier or the worker changed it: look at `git status` and `git log` there, undo what should not be there, and verify again (`capi task verify {id}`); what you leave is checked with the task."
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn many_files_are_counted() {
        let files: Vec<String> = (1..=7).map(|n| format!("{n}.md")).collect();
        assert_eq!(names(&files[..2]), "`1.md`, `2.md`");
        assert!(names(&files).ends_with("`5.md` and 2 more"));
    }
}
