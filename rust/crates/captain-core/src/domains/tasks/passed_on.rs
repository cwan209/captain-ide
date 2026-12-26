//! What one task leaves for those that wait on it. A worker's closing words are for the person
//! (Luke 12/25), and the next agent never read them anyway: its brief only named the task it had
//! waited on. So what the next one must know is a log entry of its own, and its brief quotes it.

use std::collections::HashMap;

use rusqlite::Connection;

use super::commands::waiting_for;
use super::rows::load_task;
use crate::error::OrInternal as _;
use crate::json::{js_len, js_prefix};
use crate::model::{TaskDep, TaskIntent, TaskNode};
use crate::sql::{query, resolve_id};
use crate::{Core, Result};
use captain_protocol::IdKind;

/// How such an entry begins, in every language: it is found by it.
const MARK: &str = "For the next tasks:";
/// Of one entry, and how many entries; the newest say how things are now.
const LONGEST: usize = 700;
const MOST: usize = 8;

/// `task` and all above it: what one of those waits on, it waits on.
const UP: &str = "up(id) AS (SELECT ?1 UNION SELECT t.parent_id FROM tasks t JOIN up USING (id)
    WHERE t.parent_id IS NOT NULL)";

/// The notes of the tasks that `task` waited on, those below them too.
pub(super) fn section(conn: &Connection, task: &str) -> Result<Option<String>> {
    let mut notes: Vec<(String, String)> = query(
        conn,
        &format!(
            "WITH RECURSIVE {UP}, below(id) AS (
               SELECT blocker_id FROM task_deps JOIN up ON blocked_id = up.id
               UNION SELECT t.id FROM tasks t JOIN below ON t.parent_id = below.id)
             SELECT t.title, e.payload ->> '$.text' FROM events e
             JOIN below ON e.entity_id = below.id JOIN tasks t ON t.id = below.id
             WHERE e.type = 'task.logged' AND ltrim(e.payload ->> '$.text') LIKE ?2 || '%'
             ORDER BY e.seq DESC LIMIT {MOST}"
        ),
        &[&task as &dyn rusqlite::ToSql, &MARK],
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )?;
    notes.reverse();
    let lines: Vec<String> = notes
        .iter()
        .filter_map(|(title, text)| {
            let text = text.trim().get(MARK.len()..)?.trim();
            let cut = if js_len(text) > LONGEST { "…" } else { "" };
            let text = js_prefix(text, LONGEST).replace('\n', "\n  ");
            (!text.is_empty()).then(|| format!("- {title}: {text}{cut}"))
        })
        .collect();
    Ok((!lines.is_empty()).then(|| {
        format!(
            "## Left for you\n\nNoted by the agents of the tasks this one waited on:\n\n{}",
            lines.join("\n")
        )
    }))
}

/// What a task is told of those that handed something on to it and are not done.
pub(super) fn early(
    deps: &[TaskDep],
    all: &HashMap<String, TaskNode>,
    up: &[&str],
) -> Option<String> {
    let open: Vec<String> = deps
        .iter()
        .filter(|d| d.handed_on == Some(true) && up.contains(&d.blocked_id.as_str()))
        .filter_map(|d| all.get(&d.blocker_id))
        .filter(|n| !matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled))
        .map(|n| format!("- {}", n.task.title))
        .collect();
    (!open.is_empty()).then(|| {
        format!(
            "## Not finished yet\n\nThese are still worked on; what you need of them was handed on and is on your branch:\n\n{}\n\nBuild on it and do not write or repair it yourself: tests and fixes for it still come from its own agent and are merged with your work at the end. Something you need is missing or wrong: log it on that task (`capi task log <its id> --kind note --text \"...\"`), go on with what does not need it, and say so when you hand over. What checks the finished whole comes last: you are told when one of these is done and how to get its newest work. If no other task waits for yours, it can be handed over only once these are done: with nothing else left to do, end your turn until you are told.",
            open.join("\n")
        )
    })
}

impl Core {
    /// How a worker lets those that wait start before it is done, when their work goes the same way.
    fn hand_on_early(&self, id: &str) -> Result<String> {
        let conn = &self.conn;
        let task = load_task(conn, id)?;
        if task.parent_id.is_none() || task.no_repo || self.is_pr_unit(&task)? {
            return Ok(String::new());
        }
        let next = waiting_for(conn, id)?;
        if next.is_empty() {
            return Ok(String::new());
        }
        let list: Vec<String> = next.iter().map(|t| format!("- {}", t.title)).collect();
        Ok(format!(
            "\n\nThese need not wait until you are done. Quoll starts them beside you from your first commit, a few seconds after you make it, while you go on:\n\n{}\n\nSo write what they use first, and commit it as soon as it is there and builds, before your tests, corner cases, page checks and docs. Commit nothing before that point, and leave no file out that the commit needs. From then on leave its names, signatures, files and data as they are; what has to change all the same, log for the next tasks as above.",
            list.join("\n")
        ))
    }

    /// What a worker about to start is told when others wait on its task.
    pub fn task_passes_on(&self, r: &str) -> Result<Option<String>> {
        let conn = &self.conn;
        let id = resolve_id(conn, IdKind::Task, r)?;
        load_task(conn, &id)?;
        let next: Vec<String> = query(
            conn,
            &format!(
                "WITH RECURSIVE {UP} SELECT DISTINCT t.title FROM task_deps d
                 JOIN up ON d.blocker_id = up.id JOIN tasks t ON t.id = d.blocked_id
                 WHERE t.archived_at IS NULL AND t.intent NOT IN ('done', 'cancelled')
                 ORDER BY t.ord, t.id"
            ),
            &[&id as &dyn rusqlite::ToSql],
            |r| r.get(0).or_internal(),
        )?;
        if next.is_empty() {
            return Ok(None);
        }
        let early = self.hand_on_early(&id)?;
        Ok(Some(format!(
            "## What waits on this\n\n{}\n\nTheir agents see your merged code and their own brief, never your closing message. When they need something the code does not show at a glance (a function to call, a command, a limit), log it before you hand over: `capi task log {id} --kind note --text \"{MARK} <one to three short sentences>\"`, beginning with those English words as they stand, whatever language the rest is in: the next brief is found by them. Nothing to pass on: log nothing.{early}",
            next.iter()
                .map(|t| format!("- {t}"))
                .collect::<Vec<_>>()
                .join("\n")
        )))
    }
}
