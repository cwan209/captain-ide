//! A plan with one PR per subtask is for a person who wants to use, or merge, each part as it
//! comes. Nothing told them that a part was ready: Captain hears only of the whole tree, and the PR
//! was seen by whoever happened to look (one big task with real Claude, 12/23).

use captain_core::Core;
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Captain;

/// What Captain reads when the first PR of a direct subtask is on record; `None` for any other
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
    let task = c.task_get(task_id)?.task.task;
    let Some(parent) = &task.parent_id else {
        return Ok(None);
    };
    let top = c.task_get(parent)?.task.task;
    if top.parent_id.is_some() || top.pr_per_subtask != Some(true) {
        return Ok(None);
    }
    Ok(Some(format!(
        "\"{}\", one part of \"{}\", is done and checked, and its own PR is open: {url}\nThe person asked for a PR per part, so tell them now with `capi captain say`: in one or two sentences, what they can do with this part, the link, and which PR to merge before it if its text names one (`capi source pr {url} --json`). No other step.",
        task.title, top.title
    )))
}

impl Captain {
    pub(super) fn part_pr_news(&self, event: &Value) -> Option<String> {
        self.store.query(|c| part_pr(c, event)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::part_pr;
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
        let told = news(&part, "pr").unwrap();
        assert!(told.contains("\"Bookings\", one part of \"Restaurant\""));
        assert!(told.contains("https://github.com/a/b/pull/1"));
        assert_eq!(news(&part, "report"), None);
        assert_eq!(news(&step, "pr"), None);
        assert_eq!(news(&top, "pr"), None);
        let whole = new("One PR", None, false);
        assert_eq!(news(&new("Half", Some(&whole), false), "pr"), None);
    }
}
