//! What a quiet worker has been told (`worker_handover.rs`), kept in its run's directory. It was in
//! memory only: after every daemon restart the worker, told to continue, was reminded again, stopped
//! again, and left one more card, or told its leader once more (Mac mini 12/22).

use std::path::Path;

use captain_core::{Ask, AskListParams, AskState, Core, Run};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use crate::runtime::private_dir;

const FILE: &str = "handover.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Told {
    #[default]
    Nothing,
    Reminded,
    /// Whoever leads its tree knows that it stopped.
    Reported,
}

#[must_use]
pub fn read(run_dir: &Path) -> Told {
    std::fs::read(run_dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Not kept, it is only said once more after a restart.
pub fn write(run_dir: &Path, told: Told) {
    let written = private_dir(run_dir)
        .map_err(|e| e.to_string())
        .and_then(|()| serde_json::to_vec(&told).map_err(|e| e.to_string()))
        .and_then(|b| std::fs::write(run_dir.join(FILE), b).map_err(|e| e.to_string()));
    if let Err(error) = written {
        tracing::warn!(dir = %run_dir.display(), error, "what a worker was told is not kept for a restart");
    }
}

/// The run that carries on after a restart has been told what the one before it was.
pub fn carry(from: &Path, to: &Path) {
    let told = read(from);
    if told != Told::Nothing {
        write(to, told);
    }
}

/// Whether `run` waits for an answer to an ask of its own on its task ([`open_questions`]). One that it
/// goes on without is no reason to stand still.
pub fn has_open_question(c: &Core, run: &Run, task_id: &str) -> Result<bool, CaptainError> {
    let open = open_questions(c, run, task_id)?;
    Ok(open.iter().any(|a| a.goes_on_with.is_none()))
}

/// The asks of `run`'s own still open on its task, also those from before a restart: the run that
/// carries on waits for the same answer.
pub fn open_questions(c: &Core, run: &Run, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    let mut open = c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        state: Some(AskState::Open),
        ..AskListParams::default()
    })?;
    if open.is_empty() {
        return Ok(open);
    }
    let mut own = vec![format!("run:{}", run.id)];
    let mut before = run.resumed_from.clone();
    while let Some(id) = before {
        before = c.run_get(&id)?.run.resumed_from;
        own.push(format!("run:{id}"));
    }
    open.retain(|a| own.contains(&a.author));
    Ok(open)
}
