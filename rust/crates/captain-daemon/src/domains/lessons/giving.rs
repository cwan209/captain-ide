//! The lessons kept, in the brief of a later task in the same repository: those [`picking`] found for
//! it when its first agent started.

use std::path::{Path, PathBuf};

use captain_core::domains::lessons::{Lesson, LessonListParams};
use captain_core::domains::tasks::BriefResult;
use captain_core::{Core, RunRole, Task};
use captain_protocol::CaptainError;

use super::super::workspace_config;
use super::picking;
use crate::runtime::Runtime;
use crate::store::Store;

/// Without it a worker told "from now on" also wrote it to Claude's own memory, a permission card a
/// file (seen 12/24).
const NOTED: &str = "What the person asks for beyond this task (“from now on …”) is noted when the task is finished, for later tasks. Follow it in this task, and do not write it to a memory file.";

/// Picks the lessons for a task whose agent in `role` is about to start, when it has none yet. Once
/// some were given they stay the same, so that each agent of the task works by those its page shows.
pub async fn prepare(
    rt: &Runtime,
    store: &Store,
    id: &str,
    role: RunRole,
) -> Result<(), CaptainError> {
    if role == RunRole::Verifier || !on(rt) || !given(rt, store, id)?.is_empty() {
        return Ok(());
    }
    let Some(root) = store.query(|c| in_repo(c, id))? else {
        return Ok(());
    };
    let repo = repo_of(rt, &root).display().to_string();
    let (task, kept) = store.query(|c| {
        let task = c.task_get(id)?.task.task;
        Ok::<_, CaptainError>((task, c.lesson_kept(&repo)?))
    })?;
    let ids = picking::pick(rt, &task, kept).await;
    store
        .command_as("system", |c, ctx| c.lesson_give(ctx, id, &ids))
        .map(drop)
}

/// What an agent about to start in `role` gets; the lessons in it are noted as given. A verifier
/// judges by the task alone. (An eval does not come here: its variants must all get the same.)
pub async fn hand(
    rt: &Runtime,
    store: &Store,
    id: &str,
    role: RunRole,
) -> Result<String, CaptainError> {
    if role == RunRole::Verifier {
        return Ok(store.query(|c| c.task_brief(id))?.brief);
    }
    prepare(rt, store, id, role).await?;
    prepared(rt, store, id, role)
}

/// [`hand`] once the lessons are picked: the scheduler picks those of all it starts at once.
pub fn prepared(
    rt: &Runtime,
    store: &Store,
    id: &str,
    role: RunRole,
) -> Result<String, CaptainError> {
    let mut brief = brief(rt, store, id)?.brief;
    if role == RunRole::Worker
        && let Some(next) = store.query(|c| c.task_passes_on(id))?
    {
        brief = format!("{brief}\n\n{next}");
    }
    Ok(brief)
}

/// `task.brief` with the lessons, while they are on.
pub fn brief(rt: &Runtime, store: &Store, id: &str) -> Result<BriefResult, CaptainError> {
    let mut out = store.query(|c| c.task_brief(id))?;
    if on(rt)
        && let Some(section) = store.query(|c| section(rt, c, id))?
    {
        out.brief.push_str("\n\n");
        out.brief.push_str(&section);
    }
    Ok(out)
}

/// A section that cannot be used turns nothing on.
fn on(rt: &Runtime) -> bool {
    let cfg = workspace_config::load(&rt.config.home);
    super::here(rt) && cfg.usable("lessons").is_ok() && cfg.lessons.enabled
}

/// The lessons the agents of a task got.
pub fn given(rt: &Runtime, store: &Store, id: &str) -> Result<Vec<Lesson>, CaptainError> {
    if !on(rt) {
        return Ok(Vec::new());
    }
    let p = LessonListParams {
        given_to: Some(id.to_owned()),
        ..LessonListParams::default()
    };
    Ok(store.query(|c| c.lesson_list(&p))?.items)
}

/// The top of the tree, when it works in a repository.
fn in_repo(core: &Core, id: &str) -> Result<Option<Task>, CaptainError> {
    let mut root = core.task_get(id)?.task.task;
    while let Some(up) = root.parent_id.take() {
        root = core.task_get(&up)?.task.task;
    }
    Ok(Some(root).filter(|r| !r.no_repo))
}

fn section(rt: &Runtime, core: &Core, id: &str) -> Result<Option<String>, CaptainError> {
    let Some(root) = in_repo(core, id)? else {
        return Ok(None);
    };
    let given = core
        .lesson_list(&LessonListParams {
            given_to: Some(id.to_owned()),
            ..LessonListParams::default()
        })?
        .items;
    if given.is_empty() {
        return Ok(Some(NOTED.to_owned()));
    }
    let all = core
        .lesson_kept(&repo_of(rt, &root).display().to_string())?
        .len();
    let mut lines: Vec<String> = given
        .iter()
        .map(|l| format!("- **{}** {}", one_line(&l.title), one_line(&l.body)))
        .collect();
    if all > given.len() {
        let more = all - given.len();
        lines.push(format!(
            "\n({more} more: `capi lesson list --state kept --repo {}`)",
            given.first().map_or("", |l| l.repo.as_str())
        ));
    }
    Ok(Some(format!(
        "## Lessons from earlier tasks in this repository\n\nNoted when those were finished; nobody may have checked them. One may be wrong, out of date or have nothing to do with this task: where it goes against the task or the code, the task and the code win, also in small things: a name or a text that the task gives is used exactly as it stands there. Follow the others, and when you leave one aside that does apply, say in your evidence which one and why: the check asks for each. Write in the language of this task, whatever language a lesson is in.\n\n{}\n\n{NOTED}",
        lines.join("\n")
    )))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The top level of the repository a tree works in, as git names it. By the files alone: a brief
/// is also made where nothing can wait for git.
pub(crate) fn repo_of(rt: &Runtime, root: &Task) -> PathBuf {
    let workspace = workspace_config::workspace(&rt.config);
    let dir = workspace.join(root.repo.as_deref().unwrap_or_default());
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let top = dir.ancestors().find(|d| d.join(".git").exists());
    top.map_or_else(|| dir.clone(), Path::to_path_buf)
}

#[cfg(test)]
#[path = "giving_tests.rs"]
mod tests;
