//! The lessons kept, in the brief of a later task in the same repository: a few, those
//! that share most with the task by plain word counting. On 82 real tasks that found the fitting
//! lesson as well as was needed (13 of 15 trial queries, 12/24), without a model or an index.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use captain_core::domains::lessons::{Lesson, LessonListParams};
use captain_core::domains::tasks::BriefResult;
use captain_core::{Core, RunRole, Task};
use captain_protocol::CaptainError;

use super::super::workspace_config;
use crate::runtime::Runtime;
use crate::store::Store;

const MAX_GIVEN: usize = 3;
/// Without it a worker told "from now on" also wrote it to Claude's own memory, a permission card a
/// file (seen 12/24).
const NOTED: &str = "What the person asks for beyond this task (“from now on …”) is noted when the task is finished, for later tasks. Follow it in this task, and do not write it to a memory file.";

/// What an agent about to start in `role` gets; the lessons in it are noted as given. A verifier
/// judges by the task alone. (An eval does not come here: its variants must all get the same.)
pub fn hand(rt: &Runtime, store: &Store, id: &str, role: RunRole) -> Result<String, CaptainError> {
    if role == RunRole::Verifier {
        return Ok(store.query(|c| c.task_brief(id))?.brief);
    }
    if on(rt)
        && let Some(root) = store.query(|c| in_repo(c, id))?
    {
        let given = store.query(|c| {
            let task = c.task_get(id)?.task.task;
            choose(c, &task, &repo_of(rt, &root))
        })?;
        let ids: Vec<String> = given.0.into_iter().map(|l| l.id).collect();
        store.command_as("system", |c, ctx| c.lesson_give(ctx, id, &ids))?;
    }
    Ok(brief(rt, store, id)?.brief)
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

/// The lessons for a task, and how many its repository has. Once some were given they stay the
/// same, so that each agent of the task works by those its page shows.
fn choose(core: &Core, task: &Task, repo: &Path) -> Result<(Vec<Lesson>, usize), CaptainError> {
    let kept = LessonListParams {
        state: Some("kept".into()),
        repo: Some(repo.display().to_string()),
        given_to: None,
    };
    let all = core.lesson_list(&kept)?.items;
    let given = core.lesson_list(&LessonListParams {
        given_to: Some(task.id.clone()),
        ..kept
    })?;
    let n = all.len();
    if !given.items.is_empty() {
        return Ok((given.items, n));
    }
    let about = format!("{} {} {}", task.title, task.brief, task.acceptance);
    Ok((nearest(&about, all), n))
}

fn section(rt: &Runtime, core: &Core, id: &str) -> Result<Option<String>, CaptainError> {
    let Some(root) = in_repo(core, id)? else {
        return Ok(None);
    };
    let task = core.task_get(id)?.task.task;
    let (given, all) = choose(core, &task, &repo_of(rt, &root))?;
    if given.is_empty() {
        return Ok(Some(NOTED.to_owned()));
    }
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
        "## Lessons from earlier tasks in this repository\n\nNoted when those were finished; nobody may have checked them. One may be wrong, out of date or have nothing to do with this task: where it goes against the task or the code, the task and the code win. Follow the others, and when you leave one aside that does apply, say in your evidence which one and why: the check asks for each. Write in the language of this task, whatever language a lesson is in.\n\n{}\n\n{NOTED}",
        lines.join("\n")
    )))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The top level of the repository a tree works in, as git names it. By the files alone: a brief
/// is also made where nothing can wait for git.
fn repo_of(rt: &Runtime, root: &Task) -> PathBuf {
    let workspace = workspace_config::workspace(&rt.config);
    let dir = workspace.join(root.repo.as_deref().unwrap_or_default());
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let top = dir.ancestors().find(|d| d.join(".git").exists());
    top.map_or_else(|| dir.clone(), Path::to_path_buf)
}

/// Words of three letters or more, and pairs of neighbours in scripts written without spaces.
fn terms(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let text = text.to_lowercase();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_ascii() {
            if word.len() >= 3 {
                out.insert(word.to_owned());
            }
            continue;
        }
        let chars: Vec<char> = word.chars().collect();
        out.extend(chars.windows(2).map(|p| p.iter().collect::<String>()));
    }
    out
}

/// The lessons that share most with `about`, a rare word counting more than a common one; the
/// newest first where nothing tells them apart.
fn nearest(about: &str, lessons: Vec<Lesson>) -> Vec<Lesson> {
    let about = terms(about);
    let mut with: Vec<(Lesson, HashSet<String>)> = lessons
        .into_iter()
        .map(|l| {
            let t = terms(&format!("{} {}", l.title, l.body));
            (l, t)
        })
        .collect();
    let mut seen_in: HashMap<&String, u32> = HashMap::new();
    for t in with.iter().flat_map(|(_, t)| t) {
        *seen_in.entry(t).or_default() += 1;
    }
    let all = f64::from(u32::try_from(with.len()).unwrap_or(u32::MAX));
    let weight: HashMap<String, f64> = seen_in
        .into_iter()
        .map(|(t, n)| (t.clone(), (1.0 + all / f64::from(n)).ln()))
        .collect();
    let score =
        |t: &HashSet<String>| -> f64 { t.intersection(&about).filter_map(|t| weight.get(t)).sum() };
    with.sort_by(|(_, a), (_, b)| score(b).total_cmp(&score(a)));
    with.truncate(MAX_GIVEN);
    with.into_iter().map(|(l, _)| l).collect()
}

#[cfg(test)]
#[path = "giving_tests.rs"]
mod tests;
