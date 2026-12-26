//! Work of another part of the tree that a subtask waited for. A subtask's work reaches the others
//! through its part, once all of that is done. So a subtask that waited for one task of another
//! part started without its work, leaders let whole parts wait for whole parts instead, and one
//! agent worked where three could have (Luke 12/25).

use std::path::Path;

use captain_core::{Task, TaskIntent, WorktreeRecord};
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::domains::git::land::has_no_origin;

impl Worktrees {
    /// Merges the finished work that `task` waited for into the branch of its part, `parent_id`,
    /// which the task's branch is cut from: there its own merge brings only its own change.
    /// What does not merge stays out, and the agent is told (`waited_for.rs`).
    pub(super) async fn bring_waited(
        &self,
        repo: &Path,
        task: &Task,
        parent_id: &str,
        parent_path: &Path,
    ) -> Result<(), CaptainError> {
        let waited = self.waited_across(repo, task).await?;
        if waited.is_empty() {
            return Ok(());
        }
        let lock = super::lock_for(&self.merging, parent_id);
        let _held = lock.lock().await;
        for t in waited {
            let branch = self.branch_of(&t.id);
            if !self.branch_exists(repo, &branch).await {
                continue;
            }
            let Some(tip) = self.shared_tip(repo, &t).await else {
                continue;
            };
            if self.is_ancestor(parent_path, &tip, "HEAD").await {
                continue;
            }
            if let Some((files, why)) = self
                .merge_one(parent_id, parent_path, &branch, &tip)
                .await?
            {
                tracing::warn!(
                    task = task.id,
                    waited = t.id,
                    ?files,
                    why,
                    "work a subtask waited for does not merge into its part"
                );
            }
        }
        Ok(())
    }

    /// The tasks that `task`, or a part it is in, waits for and that go out with it: finished, or
    /// what it needs of them was handed on.
    async fn waited_across(&self, repo: &Path, task: &Task) -> Result<Vec<Task>, CaptainError> {
        let root = self.root_of(&task.id)?;
        let mut out: Vec<Task> = Vec::new();
        let mut at = Some(task.id.clone());
        while let Some(id) = at {
            let got = self.store().query(|c| c.task_get(&id))?;
            let early = self.store().query(|c| c.task_handed_to(&id))?;
            for id in got.blockers {
                let t = self.task(&id)?;
                // Finished in its own part: there already, or on its way with a word about a
                // conflict. Handed on: maybe in another part, before it was moved here.
                if (early.contains(&t.id)
                    || t.intent == TaskIntent::Done && t.parent_id != task.parent_id)
                    && t.id != root.id
                    && self.root_of(&t.id)?.id == root.id
                    && !out.iter().any(|o| o.id == t.id)
                {
                    out.push(t);
                }
            }
            at = got.task.task.parent_id;
        }
        if out.is_empty() || has_no_origin(self, repo).await? {
            return Ok(out);
        }
        // Another PR's work would go out in this one's too.
        let pr_of = |id: &str| {
            let units = self.store().query(|c| c.pr_units_of(id))?;
            Ok::<_, CaptainError>(units.into_iter().map(|u| u.id).collect::<Vec<_>>())
        };
        let mine = pr_of(&task.id)?;
        let mut same = Vec::new();
        for t in out {
            if pr_of(&t.id)? == mine {
                same.push(t);
            }
        }
        Ok(same)
    }

    /// Where a part's own work starts when `base` is where its branch does: after what was brought
    /// in from other parts before anything of its own.
    pub(super) async fn after_brought_in(
        &self,
        rec: &WorktreeRecord,
        mut base: String,
    ) -> Result<String, CaptainError> {
        if self.task(&rec.task_id)?.parent_id.is_none() {
            return Ok(base);
        }
        let range = format!("{base}..refs/heads/{}", rec.branch);
        let log = [
            "log",
            "--first-parent",
            "--reverse",
            "--format=%H %s",
            &range,
        ];
        let log = self.raw(Path::new(&rec.repo), &log).await.stdout;
        if !log.contains(" Merge ") {
            return Ok(base);
        }
        let all = self.store().query(captain_core::Core::worktrees_all)?;
        for line in log.lines() {
            let from = line
                .split_once(" Merge ")
                .and_then(|(sha, branch)| Some((sha, all.iter().find(|w| w.branch == branch)?)));
            let Some((sha, from)) = from else { break };
            if from.task_id == rec.task_id
                || self.task(&from.task_id)?.parent_id.as_deref() == Some(&rec.task_id)
            {
                break;
            }
            sha.clone_into(&mut base);
        }
        Ok(base)
    }
}

#[cfg(test)]
mod tests {
    use captain_core::domains::tasks::AddDepParams;
    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use super::*;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    fn waits(f: &Fx, later: &str, first: &str) {
        let dep = AddDepParams {
            blocker_id: first.to_owned(),
            blocked_id: later.to_owned(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
    }

    fn sub(f: &Fx, title: &str, parent: &str) -> String {
        create(&f.store, json!({"title": title, "parentId": parent})).id
    }

    async fn works(f: &Fx, id: &str, file: &str, text: &str) -> String {
        let w = f.wt.ensure(id).await.unwrap();
        commit_file(Path::new(&w.path), file, text);
        w.path
    }

    /// "base" holds "skeleton" and "tables"; "pages" holds "courses", which waits for the skeleton.
    async fn site(f: &Fx) -> [String; 5] {
        let root = create(&f.store, json!({"title": "site"})).id;
        let base = sub(f, "base", &root);
        let skeleton = sub(f, "skeleton", &base);
        let pages = sub(f, "pages", &root);
        let courses = sub(f, "courses", &pages);
        waits(f, &courses, &skeleton);
        works(f, &skeleton, "app.txt", "app\n").await;
        set_intent(&f.store, &skeleton, TaskIntent::Done);
        [root, base, skeleton, pages, courses]
    }

    #[tokio::test]
    async fn a_subtask_starts_with_the_one_task_of_another_part_it_waited_for() {
        let f = fx();
        let [root, base, _, pages, courses] = site(&f).await;
        let path = works(&f, &courses, "courses.txt", "x\n").await;
        assert!(Path::new(&path).join("app.txt").exists());
        assert_eq!(f.wt.work_not_here(Path::new(&path), &courses).await, None);

        // Neither the subtask nor its part is judged by the other part's file.
        let changed = async |id: &str| {
            let own = f.wt.own_work_of(id).await.unwrap().unwrap();
            let at = f.wt.ensure(id).await.unwrap().path;
            assert!(own.landed.is_empty(), "{own:?}");
            sh_git(Path::new(&at), &["diff", "--name-only", &own.base, "HEAD"])
        };
        assert_eq!(changed(&courses).await.trim(), "courses.txt");
        set_intent(&f.store, &courses, TaskIntent::Done);
        assert!(f.wt.integrate(&pages).await.unwrap().is_empty());
        assert_eq!(changed(&pages).await.trim(), "courses.txt");

        // The other part goes on, and both go into the whole without a conflict.
        let tables = sub(&f, "tables", &base);
        works(&f, &tables, "app.txt", "app\ntables\n").await;
        for t in [&tables, &pages] {
            set_intent(&f.store, t, TaskIntent::Done);
        }
        assert!(f.wt.integrate(&base).await.unwrap().is_empty());
        set_intent(&f.store, &base, TaskIntent::Done);
        assert!(f.wt.integrate(&root).await.unwrap().is_empty());
        let whole = f.wt.ensure(&root).await.unwrap().path;
        let app = std::fs::read_to_string(Path::new(&whole).join("app.txt")).unwrap();
        assert_eq!(app, "app\ntables\n");
        assert!(Path::new(&whole).join("courses.txt").exists());
    }

    /// What an agent is told to do once the work it began on is finished: merge the branch.
    #[tokio::test]
    async fn work_merged_from_a_finished_task_is_not_ones_own() {
        let f = fx();
        let site = create(&f.store, json!({"title": "site"})).id;
        let tables = sub(&f, "tables", &site);
        let pages = sub(&f, "pages", &site);
        waits(&f, &pages, &tables);
        works(&f, &tables, "tables.txt", "one\n").await;
        f.wt.hand_on(&tables, None).await.unwrap();
        let at = works(&f, &pages, "app.txt", "app\n").await;
        works(&f, &tables, "tables.txt", "one\ntwo\n").await;
        set_intent(&f.store, &tables, TaskIntent::Done);
        assert!(f.wt.integrate(&site).await.unwrap().is_empty());
        let theirs = f.wt.branch_of(&tables);
        sh_git(Path::new(&at), &["merge", "-q", "--no-edit", &theirs]);

        let own = f.wt.own_work_of(&pages).await.unwrap().unwrap();
        assert_eq!(own.landed, []);
        let changed = ["diff", "--name-only", &own.base, "HEAD"];
        assert_eq!(sh_git(Path::new(&at), &changed).trim(), "app.txt");
    }

    /// The skeleton handed on, then took in the rest of the tables, which its part has too: the two
    /// branches share that commit as well, and it is the newer one.
    #[tokio::test]
    async fn what_was_handed_on_comes_along_though_its_task_took_in_others_work_since() {
        let f = fx();
        let root = create(&f.store, json!({"title": "site"})).id;
        let base = sub(&f, "base", &root);
        let tables = sub(&f, "tables", &base);
        let skeleton = sub(&f, "skeleton", &base);
        let pages = sub(&f, "pages", &root);
        let courses = sub(&f, "courses", &pages);
        waits(&f, &skeleton, &tables);
        waits(&f, &courses, &skeleton);
        works(&f, &tables, "tables.txt", "one\n").await;
        f.wt.hand_on(&tables, None).await.unwrap();
        let at = works(&f, &skeleton, "app.txt", "app\n").await;
        f.wt.hand_on(&skeleton, None).await.unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        works(&f, &tables, "tables.txt", "one\ntwo\n").await;
        set_intent(&f.store, &tables, TaskIntent::Done);
        assert!(f.wt.integrate(&base).await.unwrap().is_empty());
        let theirs = f.wt.branch_of(&tables);
        sh_git(Path::new(&at), &["merge", "-q", "--no-edit", &theirs]);

        let path = f.wt.ensure(&courses).await.unwrap().path;
        assert!(Path::new(&path).join("app.txt").exists());

        // And the rest of the tables is not what the skeleton's agent did.
        let own = f.wt.own_work_of(&skeleton).await.unwrap().unwrap();
        let mut ranges = own.landed;
        ranges.push((own.base, "HEAD".into()));
        let mut changed = String::new();
        for (from, to) in &ranges {
            let diff = ["diff", "--name-only", from, to];
            changed += &sh_git(Path::new(&at), &diff);
        }
        assert_eq!(changed.trim(), "app.txt");
    }

    #[tokio::test]
    async fn the_work_of_a_cancelled_part_is_named_where_another_part_has_it() {
        let f = fx();
        let [_, base, skeleton, pages, courses] = site(&f).await;
        assert_eq!(f.wt.still_ships(&base).await.unwrap(), None);
        // Both parts are empty here: merged within one second, the same subtask made the same commit
        // in each of them, which counts once.
        works(&f, &pages, "pages.txt", "x\n").await;
        works(&f, &courses, "courses.txt", "x\n").await;
        let ships = f.wt.still_ships(&base).await.unwrap().unwrap();
        assert_eq!((&ships.task_id, ships.title.as_str()), (&pages, "pages"));

        // One subtask alone: it is in its own part and in the other. The part has a commit already:
        // two merges of the same commits in one second are one commit.
        works(&f, &base, "own.txt", "b\n").await;
        f.wt.integrate(&base).await.unwrap();
        let ships = f.wt.still_ships(&skeleton).await.unwrap().unwrap();
        assert_eq!(ships.title, "base, pages");
        assert_eq!((&ships.task_id, &ships.also), (&base, &vec![pages.clone()]));
        for undo in ships.undo.split(" && ") {
            let args: Vec<&str> = undo.split(' ').skip(1).collect();
            sh_git(&f.tmp.path().join("ws"), &args);
        }
        assert_eq!(f.wt.still_ships(&skeleton).await.unwrap(), None);
        assert_eq!(f.wt.still_ships(&base).await.unwrap(), None);
        let dir = f.wt.ensure(&pages).await.unwrap().path;
        assert!(!Path::new(&dir).join("app.txt").exists());
    }

    #[tokio::test]
    async fn two_parts_that_took_it_in_within_one_second_are_both_named() {
        let f = fx();
        let [_, base, skeleton, pages, courses] = site(&f).await;
        works(&f, &courses, "courses.txt", "x\n").await;
        let dir = f.wt.ensure(&base).await.unwrap().path;
        // Same parents, same words, same second: git makes the same commit for both.
        let same = f.wt.branch_of(&pages);
        sh_git(Path::new(&dir), &["reset", "-q", "--hard", &same]);
        let ships = f.wt.still_ships(&skeleton).await.unwrap().unwrap();
        assert_eq!(ships.title, "base, pages");
    }

    #[tokio::test]
    async fn what_does_not_merge_stays_out_and_the_agent_is_told() {
        let f = fx();
        let [_, _, skeleton, pages, courses] = site(&f).await;
        let first = sub(&f, "first", &pages);
        works(&f, &first, "app.txt", "mine\n").await;
        set_intent(&f.store, &first, TaskIntent::Done);
        let path = f.wt.ensure(&courses).await.unwrap().path;
        let app = std::fs::read_to_string(Path::new(&path).join("app.txt")).unwrap();
        assert_eq!(app, "mine\n");
        let told = f.wt.work_not_here(Path::new(&path), &courses).await;
        assert!(told.unwrap().contains(&f.wt.branch_of(&skeleton)));
    }
}
