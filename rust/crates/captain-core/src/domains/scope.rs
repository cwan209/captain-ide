//! What the daemon's permission check (§10.4, `authorize` in captain-daemon) asks the store:
//! parents of tasks, the task of a run, and so on. Each resolves short ids and prefixes and
//! answers `not_found` for an unknown ref.

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};

use crate::domains::asks::load_ask;
use crate::domains::comments::task_of_thread;
use crate::domains::runs::load_run;
use crate::domains::sources::load_watch;
use crate::domains::tasks::load_task;
use crate::sql::resolve_id;
use crate::{Core, Result};

/// A task's id and its parent's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRef {
    pub id: String,
    pub parent_id: Option<String>,
}

impl Core {
    pub fn scope_task(&self, r: &str) -> Result<TaskRef> {
        let t = load_task(&self.conn, &resolve_id(&self.conn, IdKind::Task, r)?)?;
        Ok(TaskRef {
            id: t.id,
            parent_id: t.parent_id,
        })
    }

    /// The task a run belongs to (None for Captain's runs).
    pub fn scope_task_of_run(&self, r: &str) -> Result<Option<String>> {
        Ok(
            load_run(&self.conn, &resolve_id(&self.conn, IdKind::Run, r)?)?
                .run
                .task_id,
        )
    }

    /// Who an ask is routed to.
    pub fn scope_route_of_ask(&self, r: &str) -> Result<String> {
        Ok(load_ask(&self.conn, &resolve_id(&self.conn, IdKind::Ask, r)?)?.route_to)
    }

    /// The task a subscription belongs to (None for a global one).
    pub fn scope_task_of_watch(&self, r: &str) -> Result<Option<String>> {
        Ok(load_watch(
            &self.conn,
            &resolve_id(&self.conn, IdKind::Subscription, r)?,
        )?
        .task_id)
    }

    /// The task a comment thread is on (None when there is no such thread).
    pub fn scope_task_of_thread(&self, r: &str) -> Result<Option<String>> {
        task_of_thread(
            &self.conn,
            &resolve_id(&self.conn, IdKind::CommentThread, r)?,
        )
    }
}
