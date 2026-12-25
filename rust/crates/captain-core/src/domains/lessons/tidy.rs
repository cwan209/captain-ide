//! The weekly tidy-up (Luke 12/24): lessons are kept without anybody looking, so the same one comes
//! again and old ones stay. What it removes is listed for the person, who can bring it back.

use serde::Serialize;

use super::{Lesson, LessonListParams, SELECT, write};
use crate::error::OrInternal;
use crate::sql::{execute, query, select_one};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Removal {
    pub id: String,
    pub why: String,
}

impl Core {
    /// Repositories with a lesson noted since their last tidy-up, that was not after `since`. A
    /// first one waits until its oldest lesson is that old.
    pub fn lesson_untidy(&self, since: &str) -> Result<Vec<String>> {
        query(
            &self.conn,
            "SELECT l.repo FROM lessons l LEFT JOIN lesson_tidies t ON t.repo = l.repo
             WHERE l.state = 'kept' AND l.kind <> 'script' GROUP BY l.repo
             HAVING count(*) > 1 AND coalesce(max(t.tidied_at), min(l.created_at)) <= ?1
               AND max(l.created_at) > coalesce(max(t.tidied_at), '')
             ORDER BY l.repo",
            &[&since],
            |r| r.get(0).or_internal(),
        )
    }

    /// Those later tasks of `repo` can get. A `script` is for the person, who makes a task of it.
    pub fn lesson_kept(&self, repo: &str) -> Result<Vec<Lesson>> {
        let p = LessonListParams {
            state: Some("kept".into()),
            repo: Some(repo.to_owned()),
            given_to: None,
        };
        let mut kept = self.lesson_list(&p)?.items;
        kept.retain(|l| l.kind != "script");
        Ok(kept)
    }

    /// Removes them and counts `repo` as tidied up at `read_at`, when its lessons were read. One
    /// the person has decided on meanwhile stays.
    pub fn lesson_tidy(
        &mut self,
        ctx: &Ctx,
        repo: &str,
        read_at: &str,
        removals: &[Removal],
    ) -> Result<CommandOutput<usize>> {
        self.command("lesson.tidy", ctx, &(repo, read_at, removals), |tx| {
            let mut removed = 0;
            for r in removals {
                let found: Option<Lesson> = select_one(
                    tx.conn,
                    &format!(
                        "{SELECT} WHERE id = ?1 AND repo = ?2 AND state = 'kept' AND by_person = 0"
                    ),
                    &[&r.id, &repo],
                )?;
                let Some(mut lesson) = found else { continue };
                "removed".clone_into(&mut lesson.state);
                lesson.removed_why = Some(r.why.clone());
                tx.now().clone_into(&mut lesson.updated_at);
                write(tx, "lesson.removed", &lesson)?;
                removed += 1;
            }
            execute(
                tx.conn,
                "INSERT INTO lesson_tidies (repo, tidied_at) VALUES (?1, ?2)
                 ON CONFLICT(repo) DO UPDATE SET tidied_at = excluded.tidied_at",
                &[&repo, &read_at],
            )?;
            Ok(removed)
        })
    }
}
