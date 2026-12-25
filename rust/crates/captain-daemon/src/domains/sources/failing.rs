//! Which checks of a red pull request failed: GitHub's overall state, which the poll reads, only
//! says that something did, and the person got a card without the check's name (real Claude, 12/23).
//!
//! Asked apart, once per red commit, because a token may read the state and not the checks: in the
//! poll's own query that refusal would hide the whole pull request.

use std::time::Duration;

use captain_core::ObservedChange;
use futures_util::future::join_all;
use serde_json::{Value, json};

use super::service::GhFn;

/// How many are named, and how long a name may be.
const NAMED: usize = 5;
const NAME_CHARS: usize = 80;

const QUERY: &str = "query($owner: String!, $name: String!, $sha: GitObjectID!) {
  repository(owner: $owner, name: $name) { object(oid: $sha) { ... on Commit {
    statusCheckRollup { contexts(first: 100) { nodes {
      ... on CheckRun { name conclusion } ... on StatusContext { context state description }
    } } } } } } }";

/// Adds `failing`, the names of the failed checks, to each `pr.ci_failed` of `changes`, and `stuck`,
/// what the first of them says of it, when none of them failed and all could not run. Without an
/// answer from GitHub the change stays as it is.
pub async fn name<'a>(
    gh: &GhFn,
    timeout: Duration,
    changes: impl Iterator<Item = &'a mut ObservedChange>,
) {
    join_all(changes.map(|c| async {
        let Some(input) = asks(c) else { return };
        let args = ["api", "graphql", "--input", "-"]
            .map(str::to_owned)
            .to_vec();
        let Ok(out) = tokio::time::timeout(timeout, gh(args, input)).await else {
            return;
        };
        let answer = serde_json::from_str::<Value>(&out.stdout).unwrap_or_default();
        let names = failed(&answer);
        if names.is_empty() {
            tracing::warn!(item = c.item_key, "GitHub did not say which checks failed");
        } else if let Some(data) = c.change.get_mut("data").and_then(Value::as_object_mut) {
            data.insert("failing".into(), names.into());
            if let Some(why) = stuck(&answer) {
                data.insert("stuck".into(), why.into());
            }
        }
    }))
    .await;
}

fn asks(c: &ObservedChange) -> Option<String> {
    if c.change.get("kind")?.as_str()? != "pr.ci_failed" {
        return None;
    }
    let data = c.change.get("data")?;
    let (owner, name) = data.get("repo")?.as_str()?.split_once('/')?;
    let variables = json!({"owner": owner, "name": name, "sha": data.get("sha")?});
    Some(json!({"query": QUERY, "variables": variables}).to_string())
}

fn text<'a>(node: &'a Value, k: &str) -> Option<&'a str> {
    node.get(k).and_then(Value::as_str)
}

fn red(answer: &Value) -> impl Iterator<Item = &Value> {
    let nodes = answer
        .pointer("/data/repository/object/statusCheckRollup/contexts/nodes")
        .and_then(Value::as_array);
    nodes.into_iter().flatten().filter(|n| {
        matches!(
            text(n, "conclusion").or_else(|| text(n, "state")),
            Some(
                "FAILURE"
                    | "ERROR"
                    | "TIMED_OUT"
                    | "CANCELLED"
                    | "ACTION_REQUIRED"
                    | "STARTUP_FAILURE"
            )
        )
    })
}

/// A commit status is `failure` when what it checked is wrong and `error` when it could not check.
/// GitHub's own check runs do not tell the two apart.
fn stuck(answer: &Value) -> Option<String> {
    if !red(answer).all(|n| text(n, "state") == Some("ERROR")) {
        return None;
    }
    let first = red(answer).next()?;
    Some(plain(text(first, "description").unwrap_or_default()))
}

fn failed(answer: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for n in red(answer) {
        if let Some(name) = text(n, "name").or_else(|| text(n, "context")) {
            let name = plain(name);
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Whoever wrote the workflow chose the name: one short line of it, without what could end a quote.
fn plain(name: &str) -> String {
    let one_line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '`' | '<' | '>'))
        .take(NAME_CHARS)
        .collect();
    one_line.trim().to_owned()
}

/// The line a card has for them, from the change's data.
#[must_use]
pub fn line(data: &serde_json::Map<String, Value>) -> Option<String> {
    let all = data.get("failing")?.as_array()?;
    let named: Vec<String> = all
        .iter()
        .filter_map(Value::as_str)
        .take(NAMED)
        .map(|n| format!("`{n}`"))
        .collect();
    let more = match all.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    (!named.is_empty()).then(|| format!("Failed checks: {}{more}", named.join(", ")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use super::super::GhOutput;
    use super::*;

    fn change(kind: &str) -> ObservedChange {
        ObservedChange {
            item_key: "acme/app#1".into(),
            old: false,
            change: json!({"kind": kind, "data": {"repo": "acme/app", "sha": "abc"}}),
        }
    }

    async fn told(code: i32, nodes: Value, kind: &str) -> Option<String> {
        let answer = json!({"data": {"repository": {"object": {"statusCheckRollup": {"contexts": {"nodes": nodes}}}}}});
        let gh: GhFn = Arc::new(move |_, input| {
            assert!(input.contains("\"sha\":\"abc\""), "{input}");
            let stdout = answer.to_string();
            Box::pin(async move {
                GhOutput {
                    code,
                    stdout,
                    stderr: String::new(),
                }
            })
        });
        let mut c = [change(kind)];
        name(&gh, Duration::from_secs(1), c.iter_mut()).await;
        line(c[0].change["data"].as_object().unwrap())
    }

    #[tokio::test]
    async fn a_red_commit_names_its_failed_checks_once_each() {
        let nodes = json!([
            {"name": "lint", "conclusion": "FAILURE"},
            {"name": "lint", "conclusion": "FAILURE"},
            {"name": "unit", "conclusion": "SUCCESS"},
            {"context": "deploy/`x`\n<b>", "state": "ERROR"},
            {"name": "slow", "conclusion": null},
            {}
        ]);
        // gh exits 1 when the token may not read some of them, and still prints the rest.
        for code in [0, 1] {
            assert_eq!(
                told(code, nodes.clone(), "pr.ci_failed").await.as_deref(),
                Some("Failed checks: `lint`, `deploy/x b`")
            );
        }
        assert_eq!(told(0, nodes, "pr.conflict").await, None);
        assert_eq!(told(1, Value::Null, "pr.ci_failed").await, None);
    }

    #[test]
    fn stuck_is_when_no_check_failed() {
        let of = |nodes: Value| {
            stuck(
                &json!({"data": {"repository": {"object": {"statusCheckRollup": {"contexts": {"nodes": nodes}}}}}}),
            )
        };
        let mac = json!({"context": "mac", "state": "ERROR", "description": "only 27 GB\nfree"});
        let lint = |c: &str| json!({"name": "lint", "conclusion": c});
        assert_eq!(
            of(json!([lint("SUCCESS"), mac])).as_deref(),
            Some("only 27 GB free")
        );
        assert_eq!(of(json!([mac, lint("FAILURE")])), None);
        assert_eq!(of(json!([lint("SUCCESS")])), None);
    }

    #[tokio::test]
    async fn many_are_counted() {
        let nodes: Vec<Value> = (0..7)
            .map(|i| json!({"name": format!("c{i}"), "conclusion": "FAILURE"}))
            .collect();
        let said = told(0, nodes.into(), "pr.ci_failed").await.unwrap();
        assert!(said.ends_with("`c4` and 2 more"), "{said}");
    }
}
