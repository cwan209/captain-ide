//! Work goes to those that wait for it before its task is done (core `commands/hand_on.rs`): what
//! is committed so far is merged into the branch they start from, the way a finished subtask's is.

use std::path::Path;

use captain_core::domains::tasks::HandedOnParams;
use captain_core::{Task, TaskIntent, WorktreeRecord};
use captain_protocol::{CaptainError, ErrorCode};

use super::{OnBranch, Worktrees, lock_for};
use crate::domains::git::land::has_no_origin;
use crate::run_control::short_id;

/// Names enough of the files.
const FILES: usize = 5;

/// What was handed on: the task's newest commit, and the tasks that need not wait for more.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Handed {
    pub commit: String,
    pub to: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoFar {
    Nothing,
    /// Its newest commit and when that was made; the branch it goes to does not have it.
    New {
        tip: String,
        at: i64,
    },
    /// All is where others get it from, or its agent has something else checked out, as in the
    /// middle of a rebase.
    Unclear,
}

fn refuse(message: String, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, message).with_hint(hint)
}

impl Worktrees {
    /// Merges what `id` has committed into its parent's branch and lets `to` start on it; without
    /// `to`, all that wait for it.
    pub async fn hand_on(&self, id: &str, to: Option<&[String]>) -> Result<Handed, CaptainError> {
        self.hand_on_what_is(id, to, false).await
    }

    /// The same for all that wait, of a worker that goes on writing: what it has not committed yet
    /// stays with it.
    pub async fn hand_on_commits(&self, id: &str) -> Result<Handed, CaptainError> {
        self.hand_on_what_is(id, None, true).await
    }

    async fn hand_on_what_is(
        &self,
        id: &str,
        to: Option<&[String]>,
        goes_on: bool,
    ) -> Result<Handed, CaptainError> {
        let task = self.task(id)?;
        let short = short_id(&task.id);
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Err(refuse(
                format!("{short} is finished"),
                "what waits for a finished task starts by itself",
            ));
        }
        let (Some(parent_id), false) = (task.parent_id.clone(), self.is_pr_unit(&task)?) else {
            return Err(refuse(
                format!("{short} has a pull request of its own: others start once it is done"),
                "go on and hand the task over as usual",
            ));
        };
        let Some(rec) = self.record_of(&task.id)?.filter(|_| !task.no_repo) else {
            return Err(refuse(
                format!("{short} has no branch"),
                "only work in a repository can be handed on; go on and finish the task",
            ));
        };
        let repo = Path::new(&rec.repo);
        let to = self.those_that_can(repo, &task, to).await?;

        if let OnBranch::Stray(why) = self.settle_branch(&task.id).await? {
            return Err(refuse(why, "put your commits on the task's branch first"));
        }
        let dirty = if goes_on {
            Vec::new()
        } else {
            self.dirty_files(Path::new(&rec.path)).await?
        };
        if !dirty.is_empty() {
            let more = if dirty.len() > FILES { ", …" } else { "" };
            let files = dirty.iter().take(FILES).cloned().collect::<Vec<_>>();
            return Err(refuse(
                format!("not everything is committed: {}{more}", files.join(", ")),
                "commit what others need (or ignore what does not belong in the repository), then run this again",
            ));
        }
        let tip = format!("refs/heads/{}", rec.branch);
        let commit = self.g(repo, &["rev-parse", &tip]).await?;
        if commit == rec.base_sha {
            return Err(refuse(
                format!("{} has no commits yet", rec.branch),
                "commit what others need first",
            ));
        }

        let lock = lock_for(&self.merging, &parent_id);
        let held = lock.lock().await;
        let parent = self.ensure(&parent_id).await?;
        let parent_path = Path::new(&parent.path);
        if !self
            .is_ancestor(repo, &commit, &format!("refs/heads/{}", parent.branch))
            .await
        {
            let failed = self.merge_child(&parent_id, parent_path, &rec.branch);
            if let Some((files, why)) = failed.await? {
                let what = if files.is_empty() {
                    why
                } else {
                    files.join(", ")
                };
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!("your branch does not merge into {}: {what}", parent.branch),
                )
                .with_hint(format!(
                    "run `git merge {}` here, resolve it so that both sides' work survives, commit, then run this again",
                    parent.branch
                )));
            }
            self.note_merged(&task.id, parent_path, &parent.branch)
                .await?;
        }
        drop(held);

        let p = HandedOnParams {
            id: task.id,
            to: to.into_iter().map(|t| t.id).collect(),
        };
        let deps = self
            .store()
            .command_as("system", |c, ctx| c.task_handed_on(ctx, &p))?;
        Ok(Handed {
            commit,
            to: deps.into_iter().map(|d| d.blocked_id).collect(),
        })
    }

    /// What a task at work has committed that those waiting for it could start from.
    pub async fn committed(&self, rec: &WorktreeRecord) -> Result<SoFar, CaptainError> {
        let (repo, path) = (Path::new(&rec.repo), Path::new(&rec.path));
        let head = self.raw(path, &["symbolic-ref", "--short", "HEAD"]).await;
        if head.code != 0 || head.stdout.trim() != rec.branch {
            return Ok(SoFar::Unclear);
        }
        let tip = self
            .g(repo, &["rev-parse", &format!("refs/heads/{}", rec.branch)])
            .await?;
        let above = self.compared_with(repo, &rec.task_id).await?;
        let newest = async |more: &[&str]| {
            let mut args = vec!["log", "-1", "--no-merges", "--format=%ct", &tip, "--not"];
            args.extend([rec.base_sha.as_str()]);
            args.extend(more);
            // An empty commit gives nobody anything to start from.
            args.extend(["--", "."]);
            self.g(repo, &args).await
        };
        if let Ok(at) = newest(&[&above]).await?.trim().parse::<i64>() {
            let at = at * 1000;
            return Ok(SoFar::New { tip, at });
        }
        Ok(if newest(&[]).await?.trim().is_empty() {
            SoFar::Nothing
        } else {
            SoFar::Unclear
        })
    }

    /// The tasks a commit of `id` would let go on, as far as `id` holds them up.
    pub async fn could_start_on(&self, id: &str) -> Result<Vec<String>, CaptainError> {
        let task = self.task(id)?;
        let Some(rec) = self.record_of(&task.id)?.filter(|_| !task.no_repo) else {
            return Ok(Vec::new());
        };
        if task.parent_id.is_none() || self.is_pr_unit(&task)? {
            return Ok(Vec::new());
        }
        let can = self.those_that_can(Path::new(&rec.repo), &task, None);
        Ok(can.await?.into_iter().map(|t| t.id).collect())
    }

    /// Of the tasks that wait for `task`, those in `to` whose branch gets its work.
    async fn those_that_can(
        &self,
        repo: &Path,
        task: &Task,
        to: Option<&[String]>,
    ) -> Result<Vec<Task>, CaptainError> {
        let mut can = Vec::new();
        for t in self.store().query(|c| c.task_waiting_for(&task.id))? {
            if self.goes_out_with(repo, task, &t).await? {
                can.push(t);
            }
        }
        let Some(to) = to else {
            return Ok(can);
        };
        let mut out: Vec<Task> = Vec::new();
        for r in to {
            let id = self.store().query(|c| c.task_row(r))?.id;
            let Some(t) = can.iter().find(|t| t.id == id) else {
                // Told twice, or it started some other way: nothing is wrong.
                let given = self.store().query(|c| c.task_handed_to(&id))?;
                if given.contains(&task.id) {
                    continue;
                }
                let names: Vec<String> = can
                    .iter()
                    .map(|t| format!("{} \"{}\"", short_id(&t.id), t.title))
                    .collect();
                return Err(refuse(
                    format!(
                        "{r} does not wait for {}, or its work goes out apart",
                        short_id(&task.id)
                    ),
                    &if names.is_empty() {
                        "nothing can start on this task early: go on with it".to_owned()
                    } else {
                        format!("these wait for it: {}", names.join(", "))
                    },
                ));
            };
            if !out.iter().any(|o| o.id == t.id) {
                out.push(t.clone());
            }
        }
        Ok(out)
    }

    /// Whether the work of both reaches the default branch together: otherwise one would bring the
    /// other's along.
    pub(super) async fn goes_out_with(
        &self,
        repo: &Path,
        a: &Task,
        b: &Task,
    ) -> Result<bool, CaptainError> {
        if self.root_of(&a.id)?.id != self.root_of(&b.id)?.id {
            return Ok(false);
        }
        let units = |id: &str| {
            let units = self.store().query(|c| c.pr_units_of(id))?;
            Ok::<_, CaptainError>(units.into_iter().map(|u| u.id).collect::<Vec<_>>())
        };
        Ok(units(&a.id)? == units(&b.id)? || has_no_origin(self, repo).await?)
    }

    /// What others may have of `task`: all of it once it is done, else what it handed on, which is
    /// where its branch and its parent's part.
    pub(super) async fn shared_tip(&self, repo: &Path, task: &Task) -> Option<String> {
        let branch = self.branch_of(&task.id);
        let own = format!("refs/heads/{branch}");
        if task.intent == TaskIntent::Done {
            return Some(own);
        }
        let above = self.branch_of(task.parent_id.as_ref()?);
        // Where the two part does not say it. After an amend or a reset that is before all of it; and
        // when both took in the work of a third since, git names that one's commit, and what waited
        // started without this one's work, told that it was there (random test, 12/26).
        if let Some(had) = self.handed_to(repo, &branch, &above).await {
            return Some(had);
        }
        if let Ok(Some(rec)) = self.record_of(&task.id)
            && let Some(had) = self
                .handed_before_a_move(repo, &branch, &above, &rec.base_sha)
                .await
        {
            return Some(had);
        }
        let args = ["merge-base", &own, &format!("refs/heads/{above}")];
        let fork = self.raw(repo, &args).await;
        (fork.code == 0).then(|| fork.stdout.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use captain_core::domains::tasks::AddDepParams;
    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use super::*;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    fn sub(f: &Fx, title: &str, parent: &str) -> String {
        create(&f.store, json!({"title": title, "parentId": parent})).id
    }

    fn waits(f: &Fx, later: &str, first: &str) {
        let dep = AddDepParams {
            blocker_id: first.to_owned(),
            blocked_id: later.to_owned(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
    }

    async fn dir(f: &Fx, id: &str) -> std::path::PathBuf {
        f.wt.ensure(id).await.unwrap().path.into()
    }

    fn ready(f: &Fx, id: &str) -> bool {
        f.store.query(|c| c.task_get(id)).unwrap().task.ready
    }

    async fn own_files(f: &Fx, id: &str) -> String {
        let own = f.wt.own_work_of(id).await.unwrap().unwrap();
        assert!(own.landed.is_empty(), "{own:?}");
        sh_git(
            &dir(f, id).await,
            &["diff", "--name-only", &own.base, "HEAD"],
        )
    }

    #[tokio::test]
    async fn the_next_starts_on_it_and_the_rest_follows_when_it_is_done() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let (engine, page) = (sub(&f, "engine", &root), sub(&f, "page", &root));
        waits(&f, &page, &engine);
        let at = dir(&f, &engine).await;
        let to = [page.clone()];
        let early = f.wt.hand_on(&engine, Some(&to)).await.unwrap_err();
        assert!(early.body.message.contains("no commits yet"), "{early:?}");
        commit_file(&at, "engine.txt", "1");
        std::fs::write(at.join("more.txt"), "x").unwrap();
        let open = f.wt.hand_on(&engine, Some(&to)).await.unwrap_err();
        assert!(open.body.message.contains("more.txt"), "{open:?}");
        assert!(!ready(&f, &page));
        std::fs::remove_file(at.join("more.txt")).unwrap();

        let done = f.wt.hand_on(&engine, Some(&to)).await.unwrap();
        assert_eq!(done.to, to);
        assert!(ready(&f, &page));
        // The whole of it is still judged as its own, with nothing after that commit too.
        assert_eq!(own_files(&f, &engine).await.trim(), "engine.txt");
        assert_eq!(f.wt.scan_commits(&engine, None).await.unwrap(), 1);
        let its = dir(&f, &page).await;
        assert!(its.join("engine.txt").exists());
        commit_file(&at, "tests.txt", "1");
        commit_file(&its, "page.txt", "1");
        assert_eq!(own_files(&f, &page).await.trim(), "page.txt");
        assert_eq!(own_files(&f, &engine).await, "engine.txt\ntests.txt");
        let again = f.wt.hand_on(&engine, Some(&to)).await.unwrap();
        assert!(again.to.is_empty(), "told twice is no mistake");

        for id in [&engine, &page] {
            set_intent(&f.store, id, TaskIntent::Done);
        }
        assert!(f.wt.integrate(&root).await.unwrap().is_empty());
        let whole = dir(&f, &root).await;
        for file in ["engine.txt", "tests.txt", "page.txt"] {
            assert!(whole.join(file).exists(), "{file}");
        }
        assert_eq!(own_files(&f, &engine).await, "engine.txt\ntests.txt");
    }

    #[tokio::test]
    async fn one_in_another_part_gets_what_was_handed_on_and_no_more() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let (base, pages) = (sub(&f, "base", &root), sub(&f, "pages", &root));
        let (engine, page) = (sub(&f, "engine", &base), sub(&f, "page", &pages));
        waits(&f, &page, &engine);
        let at = dir(&f, &engine).await;
        commit_file(&at, "engine.txt", "1");
        f.wt.hand_on(&engine, None).await.unwrap();
        commit_file(&at, "later.txt", "1");
        let its = dir(&f, &page).await;
        assert!(its.join("engine.txt").exists() && !its.join("later.txt").exists());
        assert_eq!(f.wt.work_not_here(&its, &page).await, None);
        commit_file(&its, "page.txt", "1");
        assert_eq!(own_files(&f, &page).await.trim(), "page.txt");
    }

    /// Exploratory 12/26: it began without the work and was told that it had it.
    #[tokio::test]
    async fn one_in_another_part_gets_what_was_handed_on_and_amended_since() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let (base, pages) = (sub(&f, "base", &root), sub(&f, "pages", &root));
        let (engine, page) = (sub(&f, "engine", &base), sub(&f, "page", &pages));
        waits(&f, &page, &engine);
        let at = dir(&f, &engine).await;
        commit_file(&at, "engine.txt", "1\n");
        f.wt.hand_on(&engine, None).await.unwrap();
        std::fs::write(at.join("engine.txt"), "2\n").unwrap();
        sh_git(&at, &["commit", "-qa", "--amend", "-m", "again"]);
        let its = dir(&f, &page).await;
        assert!(its.join("engine.txt").exists());
        commit_file(&its, "page.txt", "1");
        assert_eq!(own_files(&f, &page).await.trim(), "page.txt");

        for (id, part) in [(&page, &pages), (&engine, &base)] {
            set_intent(&f.store, id, TaskIntent::Done);
            assert!(f.wt.integrate(part).await.unwrap().is_empty());
            set_intent(&f.store, part, TaskIntent::Done);
        }
        assert!(f.wt.integrate(&root).await.unwrap().is_empty());
        let whole = dir(&f, &root).await;
        let engine = std::fs::read_to_string(whole.join("engine.txt")).unwrap();
        assert_eq!(engine, "2\n", "the newest, without a conflict");
    }

    /// Exploratory 12/26: the person moved a task that had handed on its work, into the part of one
    /// that waited for it or into a third: both began without it and were told that they had it.
    #[tokio::test]
    async fn what_was_handed_on_is_there_after_the_task_is_moved() {
        for into_its_part in [true, false] {
            let f = fx();
            let root = create(&f.store, json!({"title": "site"})).id;
            let (base, pages) = (sub(&f, "base", &root), sub(&f, "pages", &root));
            let third = sub(&f, "third", &root);
            let (engine, page) = (sub(&f, "engine", &base), sub(&f, "page", &pages));
            waits(&f, &page, &engine);
            let at = dir(&f, &engine).await;
            commit_file(&at, "engine.txt", "1");
            f.wt.hand_on(&engine, None).await.unwrap();
            commit_file(&at, "later.txt", "1");
            let to = if into_its_part { &pages } else { &third };
            let version = f.store.query(|c| c.task_row(&engine)).unwrap().version;
            let p = json!({"id": engine, "newParentId": to, "expectVersion": version});
            let p = serde_json::from_value(p).unwrap();
            f.store
                .command_as("user", |c, ctx| c.task_move(ctx, &p))
                .unwrap();
            let its = dir(&f, &page).await;
            assert!(its.join("engine.txt").exists(), "{into_its_part}");
            assert!(!its.join("later.txt").exists());
            commit_file(&its, "page.txt", "1");
            assert_eq!(own_files(&f, &page).await.trim(), "page.txt");

            for id in [&page, &engine, &base, &third, &pages] {
                set_intent(&f.store, id, TaskIntent::Done);
            }
            for part in [&pages, &third, &base, &root] {
                assert!(f.wt.integrate(part).await.unwrap().is_empty());
            }
            let whole = dir(&f, &root).await;
            for file in ["engine.txt", "later.txt", "page.txt"] {
                assert!(whole.join(file).exists(), "{file}");
            }
        }
    }

    #[tokio::test]
    async fn a_conflict_is_told_to_its_worker_and_nothing_starts() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let (engine, page) = (sub(&f, "engine", &root), sub(&f, "page", &root));
        waits(&f, &page, &engine);
        let at = dir(&f, &engine).await;
        commit_file(&at, "README.md", "engine");
        let whole = dir(&f, &root).await;
        commit_file(&whole, "README.md", "whole");
        let e = f.wt.hand_on(&engine, None).await.unwrap_err();
        assert!(e.body.message.contains("README.md"), "{e:?}");
        assert!(!ready(&f, &page));
        let status = sh_git(&whole, &["status", "--porcelain"]);
        assert_eq!(status, "", "the merge is undone");
    }

    #[tokio::test]
    async fn only_one_that_waits_and_goes_out_with_it_can_be_named() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let (engine, page) = (sub(&f, "engine", &root), sub(&f, "page", &root));
        let other = create(&f.store, json!({"title": "other"})).id;
        waits(&f, &other, &engine);
        waits(&f, &page, &engine);
        commit_file(&dir(&f, &engine).await, "engine.txt", "1");
        let e =
            f.wt.hand_on(&engine, Some(std::slice::from_ref(&other)))
                .await;
        let hint = e.unwrap_err().body.hint.unwrap();
        assert!(
            hint.contains("\"page\"") && !hint.contains("\"other\""),
            "{hint}"
        );
        assert_eq!(f.wt.hand_on(&engine, None).await.unwrap().to, [page]);
        assert!(!ready(&f, &other));
    }
}
