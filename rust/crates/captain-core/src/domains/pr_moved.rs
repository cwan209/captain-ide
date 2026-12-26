//! A repository on GitHub got another name: its PRs are asked for by the old one and come back with
//! the new one. What names such a PR here follows, so that it is still one PR. What waited for its
//! merge never started, and the task showed a second PR nobody could read (exploratory test, 12/26).

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::sources::{put_watch, watches_where};
use super::wiki::artifacts;
use crate::sql::{execute, object};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

/// The PR `from` is called `to` now, both `owner/repo#12`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrMoved {
    pub from: String,
    pub to: String,
}

fn url(key: &str) -> String {
    format!("https://github.com/{}", key.replacen('#', "/pull/", 1))
}

impl Core {
    /// Gives a task's links, its subscriptions and what the sources know of the PRs the new name.
    /// Answers how many tasks' links changed.
    pub fn prs_moved(&mut self, ctx: &Ctx, p: &Vec<PrMoved>) -> Result<CommandOutput<usize>> {
        self.command("source.prsMoved", ctx, p, |tx| {
            let mut links = 0;
            for pr in p.iter().filter(|m| m.from != m.to) {
                seen(tx, pr)?;
                watched(tx, pr)?;
                links += artifacts::moved(tx, &url(&pr.from), &url(&pr.to), &pr.to)?;
            }
            Ok(links)
        })
    }
}

fn seen(tx: &Tx<'_>, pr: &PrMoved) -> Result<()> {
    // A source that has it under the new name already knows more there.
    execute(
        tx.conn,
        "UPDATE OR IGNORE watch_state SET item_key = ?2 WHERE item_key = ?1",
        &[&pr.from, &pr.to],
    )?;
    execute(
        tx.conn,
        "DELETE FROM watch_state WHERE item_key = ?1",
        &[&pr.from],
    )?;
    Ok(())
}

fn watched(tx: &mut Tx<'_>, pr: &PrMoved) -> Result<()> {
    let all = watches_where(tx.conn, "ORDER BY id", &[])?;
    for w in &all {
        let one = Value::Object(w.matcher.clone());
        if one.pointer("/itemKey/eq").and_then(Value::as_str) != Some(pr.from.as_str()) {
            continue;
        }
        execute(tx.conn, "DELETE FROM subscriptions WHERE id = ?1", &[&w.id])?;
        tx.emit(
            "subscription.removed",
            "subscription",
            &w.id,
            object(json!({ "taskId": w.task_id })),
        )?;
        let mut now = w.clone();
        now.id = tx.new_id(IdKind::Subscription)?;
        now.matcher.insert("itemKey".into(), json!({ "eq": pr.to }));
        let there = |o: &&crate::Watch| {
            (&o.task_id, &o.created_by, &o.matcher, &o.actions)
                == (&now.task_id, &now.created_by, &now.matcher, &now.actions)
        };
        if all.iter().any(|o| there(&o)) {
            continue;
        }
        put_watch(tx, &now)?;
    }
    Ok(())
}
