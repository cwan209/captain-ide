//! A plan with one PR per subtask is for a person who wants to use, or merge, each part as it
//! comes. Nothing told them that a part was ready: Captain hears only of the whole tree, and the PR
//! was seen by whoever happened to look (one big task with real Claude, 12/23).

use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Core, Task};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Captain;
use crate::domains::asks::goes_on::still_asked;

/// The task and the top-level one, when it is a subtask with its own PR.
fn part(c: &Core, id: &str) -> Result<Option<(Task, Task)>, CaptainError> {
    let task = c.task_get(id)?.task.task;
    if !c.is_pr_unit(&task)? {
        return Ok(None);
    }
    let mut top = task.clone();
    while let Some(parent) = &top.parent_id {
        top = c.task_row(parent)?;
    }
    Ok(Some((task, top)))
}

/// What Captain reads when a part is done that has a PR already: it was taken up again, for a
/// conflict or a change. Told "do not merge it yet", the person never heard that they could
/// (real Claude, 12/23). Told every time, they got the same list five times in a quarter of an hour
/// (real Claude, 12/25). `left_open` adds the comments without an answer.
fn ready_again(c: &Core, id: &str) -> Result<Option<String>, CaptainError> {
    let Some((task, top)) = part(c, id)? else {
        return Ok(None);
    };
    let prs = c.artifact_list(&ArtifactListParams {
        task_id: Some(task.id),
        root_id: None,
        kind: Some("pr".into()),
    })?;
    let Some(url) = prs.first().map(|a| &a.ref_) else {
        return Ok(None);
    };
    Ok(Some(format!(
        "\"{}\", one part of \"{}\", was taken up again and is done and checked again; its PR is updated: {url}\nSend a new list of PRs (`capi captain say --pr-list`) only when something is different for the person: a PR can be merged now that your last list called not ready, another one goes first (`capi source pr {url} --json`), or what they get with this one changed; then say in a few words what. Else say nothing: new commits, adjusted tests, a merge of main or checks that still run change nothing they can do, and you hear when its checks pass or a reviewer approves. Say nothing either if that PR is merged already. No other step, except for what stands below.",
        task.title, top.title
    )))
}

/// What Captain reads when the first PR of such a subtask is on record; `None` for any other
/// artifact.
fn part_pr(c: &Core, event: &Value) -> Result<Option<String>, CaptainError> {
    let artifact = |key: &str| {
        event
            .pointer(&format!("/payload/artifact/{key}"))
            .and_then(Value::as_str)
    };
    let (Some("pr"), Some(url), Some(task_id)) =
        (artifact("kind"), artifact("ref"), artifact("taskId"))
    else {
        return Ok(None);
    };
    let Some((task, top)) = part(c, task_id)? else {
        return Ok(None);
    };
    Ok(Some(format!(
        "\"{}\", one part of \"{}\", is done and checked, and its own PR is open: {url}\nThe person asked for a PR per part, so add it to your list of PRs now (`capi captain say --pr-list`): the link, what they can do with this part, and which PR to merge before it if its text names one (`capi source pr {url} --json`). No other step.{}",
        task.title,
        top.title,
        still_asked(c, &task.id)?
    )))
}

impl Captain {
    pub(super) fn part_again_news(&self, task_id: &str) -> Option<String> {
        self.store
            .query(|c| ready_again(c, task_id))
            .unwrap_or_default()
    }

    pub(super) fn part_pr_news(&self, event: &Value) -> Option<String> {
        self.store.query(|c| part_pr(c, event)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{part_pr, ready_again};
    use crate::testkit;

    #[tokio::test]
    async fn only_the_pr_of_a_direct_subtask_with_its_own_pr_is_news() {
        let rt = testkit::runtime();
        let store = testkit::store(&rt);
        let new = |title: &str, parent: Option<&str>, own: bool| {
            let mut p = json!({"title": title, "phase": "approved", "parentId": parent});
            if own {
                p["prPerSubtask"] = json!(true);
            }
            let p = serde_json::from_value(p).unwrap();
            store
                .command_as("user", |c, ctx| c.task_create(ctx, &p))
                .unwrap()
                .task
                .id
        };
        let news = |id: &str, kind: &str| {
            let p = json!({"taskId": id, "kind": kind, "ref": "https://github.com/a/b/pull/1"});
            let p = serde_json::from_value(p).unwrap();
            let added = store
                .command_as("system", |c, ctx| c.artifact_add(ctx, &p))
                .unwrap();
            let e = json!({"payload": {"artifact": added.artifact}});
            store.query(|c| part_pr(c, &e)).unwrap()
        };
        let top = new("Restaurant", None, true);
        let part = new("Bookings", Some(&top), false);
        let step = new("Rules", Some(&part), false);
        let again = |id: &str| store.query(|c| ready_again(c, id)).unwrap();
        assert_eq!(again(&part), None, "its first PR is news of its own");
        let told = news(&part, "pr").unwrap();
        assert!(told.contains("\"Bookings\", one part of \"Restaurant\""));
        assert!(told.contains("https://github.com/a/b/pull/1"));
        let back = again(&part).unwrap();
        assert!(back.contains("only when something is different for the person"));
        assert!(back.contains("taken up again") && back.contains("/pull/1"));
        assert_eq!(news(&part, "report"), None);
        assert_eq!(news(&step, "pr"), None);
        assert_eq!(news(&top, "pr"), None);
        assert_eq!((again(&step), again(&top)), (None, None));
        let whole = new("One PR", None, false);
        assert_eq!(news(&new("Half", Some(&whole), false), "pr"), None);
    }
}
