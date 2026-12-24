//! Rows of the chat the database did not take, as on a full disk (exploratory round 121, 12/24): the
//! person's message had been sent, and was in the chat neither then nor after the restart that
//! follows a full disk. An answer to it was missing the same way, and a message without one was not
//! given to Captain again. They are kept here and go into the chat once it takes them.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use captain_core::domains::captain::AddMessageParams;
use captain_core::{CaptainMessage, Origin};
use captain_protocol::{CaptainError, ErrorCode};

use super::Captain;
use crate::domains::captain::chat::ChatRow;
use crate::domains::verify::in_flight::InFlightFile;

/// The only entry: they stay in one order.
const ROWS: &str = "rows";

#[derive(Debug)]
pub(super) struct Rows {
    file: InFlightFile<Vec<AddMessageParams>>,
    /// One at a time, so that none goes into the chat twice or before an older one.
    turn: Mutex<()>,
}

impl Rows {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "chat-unrecorded.json");
        file.load();
        Self {
            file,
            turn: Mutex::new(()),
        }
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first(&self) -> Option<AddMessageParams> {
        self.file.get(ROWS)?.into_iter().next()
    }

    /// Whether the person's `text` to this run waits here.
    pub(super) fn has(&self, run_id: &str, text: &str) -> bool {
        let rows = self.file.get(ROWS).unwrap_or_default();
        rows.iter()
            .any(|p| p.run_id == run_id && p.origin == Origin::User && p.body == text)
    }

    fn push(&self, p: AddMessageParams) {
        self.file
            .update(|m| m.entry(ROWS.to_owned()).or_default().push(p));
    }

    fn drop_first(&self) {
        self.file.update(|m| {
            let Some(v) = m.get_mut(ROWS) else { return };
            v.remove(0);
            if v.is_empty() {
                m.remove(ROWS);
            }
        });
    }
}

fn params(run_id: &str, row: &ChatRow) -> AddMessageParams {
    AddMessageParams {
        run_id: run_id.to_owned(),
        turn_id: row.turn_id.clone(),
        origin: row.origin,
        kind: row.kind,
        body: row.body.clone(),
        ok: row.ok,
    }
}

impl Captain {
    fn add(&self, p: &AddMessageParams, actor: &str) -> Result<CaptainMessage, CaptainError> {
        self.store
            .command_as(actor, |c, ctx| c.captain_add_message(ctx, p))
            .map(|r| r.message)
    }

    pub(super) fn record(
        &self,
        run_id: &str,
        row: &ChatRow,
        actor: &str,
    ) -> Result<CaptainMessage, CaptainError> {
        self.record_owed();
        self.add(&params(run_id, row), actor)
    }

    pub(super) fn record_logged(&self, run_id: &str, row: &ChatRow) {
        let _turn = self.unrecorded.turn();
        let p = params(run_id, row);
        if self.add_owed() {
            let Err(e) = self.add(&p, "system") else {
                return;
            };
            tracing::warn!(run_id, error = %e, "dock row not recorded");
            if e.body.code != ErrorCode::Internal {
                return;
            }
        }
        self.unrecorded.push(p);
    }

    /// Puts what the database refused before into the chat, if it takes it now.
    pub(super) fn record_owed(&self) {
        let _turn = self.unrecorded.turn();
        self.add_owed();
    }

    /// Whether nothing is left that belongs before the next row.
    fn add_owed(&self) -> bool {
        while let Some(p) = self.unrecorded.first() {
            if let Err(e) = self.add(&p, "system")
                && e.body.code == ErrorCode::Internal
            {
                return false;
            }
            self.unrecorded.drop_first();
        }
        true
    }
}
