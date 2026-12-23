//! `capi task set <id> --intent done` on a task with unfinished subtasks stops their agents and
//! starts none of the rest. The app asks before it does that, so `capi` does too.

use captain_client::{CallOptions, Connection};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

/// Refuses the call when it would end unfinished subtasks.
pub fn ask_first(conn: &Connection, method: &str, params: &Value) -> Result<(), CaptainError> {
    if method != "task.update" || params["patch"]["intent"] != "done" {
        return Ok(());
    }
    // A task that is not there is for the call itself to name.
    let Ok(tree) = conn.call(
        "task.tree",
        &json!({"rootId": params["id"]}),
        &CallOptions::default(),
    ) else {
        return Ok(());
    };
    match unfinished(&tree) {
        0 => Ok(()),
        n => Err(CaptainError::new(
            ErrorCode::ConfirmRequired,
            format!("{n} subtask(s) of this task are not finished"),
        )
        .with_hint(
            "marking it done stops their agents, starts none of the rest and leaves their commits on their own branches; repeat with --yes if that is meant",
        )),
    }
}

/// Approved subtasks at any depth that are neither done nor cancelled. The first node is the task.
fn unfinished(tree: &Value) -> usize {
    let nodes = tree["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    nodes
        .iter()
        .skip(1)
        .filter(|n| n["phase"] == "approved" && n["archivedAt"].is_null())
        .filter(|n| n["intent"] != "done" && n["intent"] != "cancelled")
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_would_be_cut_short() {
        let n = |phase, intent| json!({"phase": phase, "intent": intent, "archivedAt": null});
        let tree = json!({"nodes": [
            n("approved", "todo"), n("approved", "todo"), n("approved", "verify"),
            n("draft", "todo"), n("approved", "done"), n("approved", "cancelled"),
        ]});
        assert_eq!(unfinished(&tree), 2);
        assert_eq!(unfinished(&json!({})), 0);
    }
}
