//! A finished subtask is merged into its parent's branch at once (§19.3), so cancelling or deleting
//! it later does not take its changes out: they shipped with the tree and nobody was told
//! (exploratory V7, 12/22). Captain does not take them out by itself, as other subtasks may build
//! on them; it says so, with the command that does.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use captain_core::{Task, TaskIntent, TaskTreeParams, WorktreeRecord};
use captain_protocol::CaptainError;
use serde::Serialize;

use super::pin::refs;
use super::{Worktrees, lock_for};
use crate::domains::git::land::git_in;
use crate::domains::git::ship::again::delivered;

/// How long the person's cancel or delete waits for a merge under way.
#[cfg(not(test))]
const MERGE_WAIT: Duration = Duration::from_secs(5);
/// A merge took longer than that on a Mac busy with other builds (12/23).
#[cfg(test)]
const MERGE_WAIT: Duration = Duration::from_secs(60);

/// Where the changes of a subtask that is going away already are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StillShips {
    /// The task they ship with: the subtask's parent, or one whose PR is stacked on its PR.
    pub task_id: String,
    pub title: String,
    pub branch: String,
    /// The command that takes them out of that branch.
    pub undo: String,
    /// Further tasks they ship with, named in the texts above.
    #[serde(skip)]
    pub also: Vec<String>,
}

/// What `merged_into` found so far, and every merge it looked at with the task whose branch has it.
#[derive(Default)]
struct Found {
    ships: Option<StillShips>,
    merges: HashSet<(String, String)>,
}

impl Worktrees {
    /// `None` when nothing of `task_id` is in its parent's branch or another part's, or all of it is on the default
    /// branch already. Also when git cannot tell (the repository was moved, the parent's branch is
    /// gone): it is a remark, and must not keep the task from being cancelled or deleted.
    pub async fn still_ships(&self, task_id: &str) -> Result<Option<StillShips>, CaptainError> {
        let task = self.task(task_id)?;
        let Some(parent) = &task.parent_id else {
            return Ok(None);
        };
        // Its own PR delivers it, not the parent's branch; one stacked on it has its commits too.
        if self.is_pr_unit(&task)? {
            let found = self.ships_above(&task).await;
            return Ok(found.unwrap_or_else(|e| {
                tracing::warn!(task = task_id, error = %e, "cannot tell whether its changes ship anyway");
                None
            }));
        }
        // The branch above a part is never pushed: the PRs of its subtasks deliver it.
        if self.store().query(|c| c.is_pr_part(&task))? {
            return Ok(None);
        }
        // By subject (`merge_one`), which survives a parent branch that other work was merged into.
        let subject = |id: &str| format!("Merge {}", self.branch_of(id));
        let mut found = Found::default();
        let own = HashSet::from([subject(&task.id)]);
        if let Some(into) = self.record_of(parent)? {
            self.merged_into(&into, &own, &mut found).await?;
        }
        // Subtasks of other parts that waited for one of these brought its work into theirs
        // (`across_parts.rs`): it went out with those, though the whole part was cancelled
        // (exploratory TQ111, 12/25).
        let (root, going) = (self.root_of(&task.id)?.id, self.subtree(&task.id)?);
        let all: HashSet<String> = going.iter().map(|id| subject(id)).collect();
        let mut others = Vec::new();
        for w in self.store().query(|c| c.worktrees_in_subtree(&root))? {
            if w.task_id != *parent
                && !going.contains(&w.task_id)
                && let Some(depth) = self.depth_if_wanted(&w.task_id)?
            {
                others.push((depth, w));
            }
        }
        // What was cut from a branch has its merges too: they are taken out there.
        others.sort_by_key(|(depth, _)| *depth);
        for (_, other) in others {
            self.merged_into(&other, &all, &mut found).await?;
        }
        Ok(found.ships)
    }

    /// How far a task is from the top; `None` when it, or one above it, was given up.
    fn depth_if_wanted(&self, id: &str) -> Result<Option<usize>, CaptainError> {
        let (mut at, mut depth) = (Some(id.to_owned()), 0);
        while let Some(id) = at {
            let t = self.task(&id)?;
            if t.archived_at.is_some() || t.intent == TaskIntent::Cancelled {
                return Ok(None);
            }
            (at, depth) = (t.parent_id, depth + 1);
        }
        Ok(Some(depth))
    }

    /// The tasks above this one.
    fn above(&self, id: &str) -> Result<Vec<String>, CaptainError> {
        let (mut at, mut above) = (self.task(id)?.parent_id, Vec::new());
        while let Some(id) = at {
            at = self.task(&id)?.parent_id;
            above.push(id);
        }
        Ok(above)
    }

    /// The task and those under it.
    fn subtree(&self, id: &str) -> Result<HashSet<String>, CaptainError> {
        let tree = TaskTreeParams {
            root_id: Some(id.to_owned()),
            ..TaskTreeParams::default()
        };
        let nodes = self.store().query(|c| c.task_tree(&tree))?.nodes;
        Ok(nodes.into_iter().map(|n| n.task.id).collect())
    }

    /// Adds to `found` the merges with one of these subjects in the branch `into`, unless they were
    /// taken out or are on the default branch.
    async fn merged_into(
        &self,
        into: &WorktreeRecord,
        subjects: &HashSet<String>,
        found: &mut Found,
    ) -> Result<(), CaptainError> {
        if into.removed_at.is_some() || !Path::new(&into.path).is_dir() {
            return Ok(());
        }
        // It may be going in right now: said to be out, it shipped without a word (exploratory C22,
        // 12/23). Not for long: a hook of the repository can keep a merge busy.
        let merging = lock_for(&self.merging, &into.task_id);
        let _held = tokio::time::timeout(MERGE_WAIT, merging.lock()).await;
        let repo = Path::new(&into.repo);
        // Every merge of it: one that was reopened and finished again has several.
        let tip = format!("refs/heads/{}", into.branch);
        let not_landed = self.not_on(repo, &self.default_branch(repo).await).await;
        let grep: Vec<String> = subjects.iter().map(|s| format!("--grep={s}")).collect();
        let mut args = vec!["log", "--first-parent", "--merges", "--fixed-strings"];
        args.extend(grep.iter().map(String::as_str));
        args.extend(["--format=%H %s", &tip]);
        let mut taken_out = vec!["log", "--format=%b", "--grep=^This reverts commit", &tip];
        args.extend(not_landed.iter().map(String::as_str));
        taken_out.extend(not_landed.iter().map(String::as_str));
        let (log, taken_out) = match (self.g(repo, &args).await, self.g(repo, &taken_out).await) {
            (Ok(l), Ok(t)) => (l, t),
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(into = into.task_id, error = %e, "cannot tell whether changes ship anyway");
                return Ok(());
            }
        };
        // Only what the branch was cut from can have handed it a merge. Two parts that take the same
        // subtask in within one second make the same commit, each its own.
        let above = self.above(&into.task_id)?;
        let mut new = |sha: &str| {
            let had = |id: &String| found.merges.contains(&(id.clone(), sha.to_owned()));
            let cut_with_it = above.iter().any(had);
            found.merges.insert((into.task_id.clone(), sha.to_owned()));
            !cut_with_it
        };
        let merges: Vec<&str> = log
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(sha, s)| subjects.contains(*s) && new(sha))
            .filter(|(sha, _)| !taken_out.contains(sha))
            .map(|(sha, _)| sha.get(..12).unwrap_or(sha))
            .collect();
        if merges.is_empty() {
            return Ok(());
        }
        let undo = format!(
            "{} revert --no-edit -m 1 {}",
            git_in(Path::new(&into.path)),
            merges.join(" ")
        );
        let title = self.task(&into.task_id)?.title;
        if let Some(f) = &mut found.ships {
            let _ = write!(f.title, ", {title}");
            let _ = write!(f.branch, ", {}", into.branch);
            let _ = write!(f.undo, " && {undo}");
            f.also.push(into.task_id.clone());
        } else {
            found.ships = Some(StillShips {
                task_id: into.task_id.clone(),
                title,
                branch: into.branch.clone(),
                undo,
                also: Vec::new(),
            });
        }
        Ok(())
    }

    /// A subtask with its own PR goes away: the PRs stacked on it still have its commits, and
    /// would bring them to the default branch.
    async fn ships_above(&self, unit: &Task) -> Result<Option<StillShips>, CaptainError> {
        let Some(rec) = self.record_of(&unit.id)? else {
            return Ok(None);
        };
        let repo = Path::new(&rec.repo);
        let gone = format!("refs/heads/{}", rec.branch);
        let not_landed = self.not_on(repo, &self.default_branch(repo).await).await;
        let mut own = vec!["rev-list".to_owned(), "--no-merges".into(), gone.clone()];
        own.extend(not_landed.iter().cloned());
        for below in self.stacked_on(repo, unit).await? {
            own.push(format!("^refs/heads/{}", self.branch_of(&below.id)));
        }
        let own = self.g(repo, &refs(&own)).await?;
        let mut above = Vec::new();
        for t in self.other_units(unit)? {
            let Some(w) = self.record_of(&t.id)? else {
                continue;
            };
            if t.archived_at.is_none()
                && t.intent != TaskIntent::Cancelled
                && w.removed_at.is_none()
                && Path::new(&w.path).is_dir()
            {
                let tip = format!("refs/heads/{}", w.branch);
                let mut args = vec!["rev-list", &tip];
                args.extend(not_landed.iter().map(String::as_str));
                let has = self.g(repo, &args).await?;
                let has: HashSet<String> = has.lines().map(str::to_owned).collect();
                if own.lines().any(|sha| has.contains(sha)) {
                    above.push((has, t, w, tip));
                }
            }
        }
        // Lower ones first: what is taken out there goes up the stack when that PR is merged.
        above.sort_by_key(|(has, ..)| has.len());
        let mut seen: HashSet<String> = HashSet::new();
        let mut found: Option<StillShips> = None;
        for (has, t, w, tip) in above {
            // Its own PR is merged: nothing of it ships any more.
            if delivered(self, repo, &w.branch).await? {
                continue;
            }
            let on = self.stacked_on(repo, &t).await?;
            seen.insert(t.id.clone());
            if on.iter().any(|b| seen.contains(&b.id)) {
                continue;
            }
            let mut reverts = vec!["log", "--format=%b", "--grep=^This reverts commit", &tip];
            reverts.extend(not_landed.iter().map(String::as_str));
            let taken_out = self.g(repo, &reverts).await?;
            let shas: Vec<&str> = own
                .lines()
                .filter(|sha| has.contains(*sha) && !taken_out.contains(sha))
                .map(|sha| sha.get(..12).unwrap_or(sha))
                .collect();
            if shas.is_empty() {
                continue;
            }
            let git = git_in(Path::new(&w.path));
            let mut undo = format!("{git} revert --no-edit {}", shas.join(" "));
            // Nobody pushes what a person commits on a finished subtask.
            let pushed = self.remote_ref(repo, &w.branch).await;
            if self.is_ancestor(repo, &pushed, &tip).await {
                let _ = write!(
                    undo,
                    " && {git} push {} {}",
                    self.remote_name(repo).await,
                    w.branch
                );
            }
            // Several PRs side by side on this one: one command for all.
            if let Some(f) = &mut found {
                let _ = write!(f.title, ", {}", t.title);
                let _ = write!(f.undo, " && {undo}");
            } else {
                found = Some(StillShips {
                    task_id: t.id,
                    title: t.title,
                    branch: w.branch,
                    undo,
                    also: Vec::new(),
                });
            }
        }
        // Merged by a squash: the default branch has the changes, though not these commits.
        if found.is_some() && delivered(self, repo, &rec.branch).await? {
            return Ok(None);
        }
        Ok(found)
    }

    /// For the history of the task they ship with: its agent, and whoever wonders later, never saw the reply.
    pub fn note_still_ships(&self, title: &str, how: &str, s: &StillShips) {
        let text = format!(
            "\"{title}\" was {how}, but its changes are already in {} and ship with it. To take them out: {}",
            s.branch, s.undo
        );
        for id in std::iter::once(&s.task_id).chain(&s.also) {
            if let Err(e) = self.log_note(id, text.clone()) {
                tracing::warn!(task = id, error = %e, "changes that ship anyway are not noted");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::tests::fx;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    #[tokio::test]
    async fn merged_work_is_named_until_it_is_taken_out() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"})).id;
        let parent = f.wt.ensure(&root).await.unwrap().path;
        let mut kids = Vec::new();
        for file in ["a.txt", "b.txt"] {
            let t = create(&f.store, json!({"title": file, "parentId": root})).id;
            let w = f.wt.ensure(&t).await.unwrap();
            commit_file(Path::new(&w.path), file, "x\n");
            kids.push((t, w.path));
        }
        let (a, dir) = &kids[0];
        assert_eq!(f.wt.still_ships(a).await.unwrap(), None, "not merged yet");
        set_intent(&f.store, a, TaskIntent::Done);
        f.wt.integrate(&root).await.unwrap();
        // Reopened and finished again: two merges to take out.
        commit_file(Path::new(dir), "a.txt", "y\n");
        f.wt.integrate(&root).await.unwrap();

        let s = f.wt.still_ships(a).await.unwrap().unwrap();
        assert_eq!((&s.task_id, s.title.as_str()), (&root, "root"));
        assert_eq!(s.branch, f.wt.branch_of(&root));
        assert_eq!(f.wt.still_ships(&kids[1].0).await.unwrap(), None);
        assert_eq!(f.wt.still_ships(&root).await.unwrap(), None);

        let undo: Vec<&str> = s.undo.split(' ').skip(3).collect();
        assert_eq!(undo.len(), 6, "{}", s.undo);
        sh_git(Path::new(&parent), &undo);
        assert!(!Path::new(&parent).join("a.txt").exists());
        assert_eq!(f.wt.still_ships(a).await.unwrap(), None, "taken out");
    }

    #[tokio::test]
    async fn a_merge_under_way_is_waited_for() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"})).id;
        let part = create(&f.store, json!({"title": "part", "parentId": root})).id;
        let dir = f.wt.ensure(&part).await.unwrap().path;
        f.wt.ensure(&root).await.unwrap();
        commit_file(Path::new(&dir), "a.txt", "x\n");
        set_intent(&f.store, &part, TaskIntent::Done);
        let (merged, ships) = tokio::join!(f.wt.integrate(&root), f.wt.still_ships(&part));
        merged.unwrap();
        assert!(ships.unwrap().is_some());
    }

    #[tokio::test]
    async fn work_already_on_the_default_branch_is_not_news() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"})).id;
        f.wt.ensure(&root).await.unwrap();
        let a = create(&f.store, json!({"title": "a", "parentId": root})).id;
        let w = f.wt.ensure(&a).await.unwrap();
        commit_file(Path::new(&w.path), "a.txt", "x\n");
        set_intent(&f.store, &a, TaskIntent::Done);
        f.wt.integrate(&root).await.unwrap();
        assert!(f.wt.still_ships(&a).await.unwrap().is_some());
        let branch = f.wt.branch_of(&root);
        sh_git(f.wt.workspace(), &["merge", "-q", "--ff-only", &branch]);
        assert_eq!(f.wt.still_ships(&a).await.unwrap(), None);
    }

    /// Exploratory MR31 (12/23): the lower of two stacked PRs was cancelled, and its changes
    /// went out with the upper one without a word.
    #[tokio::test]
    async fn the_pr_stacked_on_a_cancelled_one_is_named() {
        let f = fx();
        let repo = f.tmp.path().join("ws");
        let url = "https://github.com/acme/app.git";
        sh_git(&repo, &["remote", "add", "origin", url]);
        let root = create(&f.store, json!({"title": "root", "prPerSubtask": true})).id;
        let mut kids: Vec<(String, String)> = Vec::new();
        for file in ["a.txt", "b.txt", "c.txt"] {
            let t = create(&f.store, json!({"title": file, "parentId": root})).id;
            if let Some((below, _)) = kids.last() {
                let dep = captain_core::domains::tasks::AddDepParams {
                    blocker_id: below.clone(),
                    blocked_id: t.clone(),
                };
                f.store
                    .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
                    .unwrap();
            }
            let w = f.wt.ensure(&t).await.unwrap();
            commit_file(Path::new(&w.path), file, "x\n");
            set_intent(&f.store, &t, TaskIntent::Done);
            kids.push((t, w.path));
        }
        let [(low, _), (mid, mid_dir), (top, _)] = &kids[..] else {
            unreachable!()
        };
        assert_eq!(f.wt.still_ships(top).await.unwrap(), None, "nothing above");
        let s = f.wt.still_ships(mid).await.unwrap().unwrap();
        assert_eq!(&s.task_id, top);
        assert_eq!(
            s.undo.matches(' ').count(),
            5,
            "only its own commit: {}",
            s.undo
        );

        let s = f.wt.still_ships(low).await.unwrap().unwrap();
        assert_eq!((&s.task_id, s.title.as_str()), (mid, "b.txt"));
        assert!(!s.undo.contains("push"), "never pushed: {}", s.undo);
        let pushed = format!("refs/remotes/origin/{}", s.branch);
        sh_git(&repo, &["update-ref", &pushed, &s.branch]);
        let s = f.wt.still_ships(low).await.unwrap().unwrap();
        let (undo, push) = s.undo.split_once(" && ").unwrap();
        assert!(push.ends_with(&format!("push origin {}", s.branch)));
        let sha = undo.rsplit(' ').next().unwrap();
        sh_git(Path::new(mid_dir), &["revert", "--no-edit", sha]);
        assert_eq!(f.wt.still_ships(low).await.unwrap(), None, "taken out");
        assert!(!Path::new(mid_dir).join("a.txt").exists());
        assert!(Path::new(mid_dir).join("b.txt").exists());
    }
}
