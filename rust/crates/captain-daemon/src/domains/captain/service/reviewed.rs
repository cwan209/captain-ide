//! What reviewers wrote on a PR is worked in, and nobody answers them: Quoll writes nothing on
//! GitHub by itself. The person did not hear that, nor what the agent chose where a reviewer had
//! only asked, and learned of a rename half an hour later (real Claude, 12/25).

use captain_core::{Core, ReadEventsParams};
use captain_protocol::CaptainError;
use serde_json::Value;

use crate::domains::sources::pr_checks::newest_pr;
use crate::domains::sources::pr_status::pr_key_of;

/// When the task was done before this time; empty the first time. Older comments were news then.
fn done_before(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        limit: Some(10_000),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let done = |e: &&captain_core::Event| {
        e.kind == "task.updated"
            && e.payload
                .get("after")
                .and_then(|a| a.get("intent")?.as_str())
                == Some("done")
    };
    let before = events.iter().rev().filter(done).nth(1);
    Ok(before.map(|e| e.ts.clone()).unwrap_or_default())
}

/// Who wrote on the PR since `since` without an answer from its owner's login, and how many
/// comments that are. An approval without comments on the code waits for nothing.
fn unanswered(snapshot: &Value, since: &str) -> (Vec<String>, usize) {
    let of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let viewer = of(snapshot, "viewer");
    let all = snapshot.get("comments").and_then(Value::as_array);
    let all: Vec<&Value> = all.into_iter().flatten().collect();
    let answered = all.iter().filter(|v| of(v, "author") == viewer);
    let answered = answered.map(|v| of(v, "at")).max().unwrap_or_default();
    let (mut who, mut count) = (Vec::new(), 0);
    for v in all {
        let (author, at) = (of(v, "author"), of(v, "at"));
        if author == viewer || at.as_str() <= since || at <= answered {
            continue;
        }
        let inline = v
            .get("inline")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if inline == 0 && of(v, "state") == "APPROVED" {
            continue;
        }
        let n = inline + usize::from(!of(v, "body").trim().is_empty());
        if n > 0 && !who.contains(&author) {
            who.push(author);
        }
        count += n;
    }
    (who, count)
}

/// For the news that a task is done; empty when nobody waits for an answer on its PR.
pub(super) fn no_answer_yet(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let Some((url, Some(pr))) = newest_pr(c, task_id)? else {
        return Ok(String::new());
    };
    let Some(key) = pr_key_of(&url).filter(|_| pr.state == "OPEN") else {
        return Ok(String::new());
    };
    let since = done_before(c, task_id)?;
    for source in c.source_list()? {
        let Some(item) = c.source_items(&source.id)?.remove(&key) else {
            continue;
        };
        let (who, count) = unanswered(&item.snapshot, &since);
        if count == 0 {
            return Ok(String::new());
        }
        let who: Vec<String> = who.iter().map(|w| format!("@{w}")).collect();
        let (comments, have) = if count == 1 {
            ("comment", "has")
        } else {
            ("comments", "have")
        };
        return Ok(format!(
            "\n{count} {comments} by {} on {url} {have} no answer on GitHub: Quoll writes none there by itself. Read them (`capi captain read-pr {url}`) and what the agent did about each (`capi task history {task_id}`, or that of the subtask that did it). Tell the person in a few words what became of each, with what the agent chose itself where the reviewer only asked, that GitHub has no answer yet, and that you can post one if they like.",
            who.join(", ")
        ));
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn comments_count_until_the_login_answers() {
        let line = |body: &str| json!({"path": "a.rs", "line": 3, "body": body, "reply": false});
        let mut pr = json!({"viewer": "luke", "comments": [
            {"kind": "review", "author": "old", "at": "2026-12-25T09:00:00Z", "body": "Old."},
            {"kind": "review", "author": "kim", "at": "2026-12-25T12:29:06Z", "body": "",
             "state": "CHANGES_REQUESTED", "inline": [line("no index"), line("rename?")]},
            {"kind": "comment", "author": "bo", "at": "2026-12-25T12:30:00Z", "body": "And a test"},
            {"kind": "review", "author": "ann", "at": "2026-12-25T12:31:00Z", "body": "Thanks",
             "state": "APPROVED"},
        ]});
        let since = "2026-12-25T10:00:00.000Z";
        let named = |who: &[&str]| who.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(unanswered(&pr, since), (named(&["kim", "bo"]), 3));
        let own = json!({"kind": "comment", "author": "luke", "at": "2026-12-25T12:29:30Z", "body": "Done"});
        pr["comments"].as_array_mut().unwrap().push(own);
        assert_eq!(unanswered(&pr, since), (named(&["bo"]), 1));
    }
}
