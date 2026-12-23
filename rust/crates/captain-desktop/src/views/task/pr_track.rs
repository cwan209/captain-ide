//! 刷新状态 on a PR no source polls starts following it: the desktop keeps its own `github-pr`
//! source, `desktop-prs` (not the person's own PRs: `mine` off), adds the PR to its `prs`, polls
//! it once and reads the status again. Without this the button only reread a poll that never
//! happens (Mac mini 12/21).
//!
//! Results are external data: parsed leniently with serde, unknown fields ignored.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::menu::calls::Call;

/// The desktop's own source; a person can remove it like any other.
pub const SOURCE: &str = "desktop-prs";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Look {
    found: bool,
}

/// Whether `source.pr` found the PR in any source.
#[must_use]
pub fn tracked(result: &Value) -> bool {
    serde_json::from_value::<Look>(result.clone()).is_ok_and(|l| l.found)
}

/// `https://github.com/o/r/pull/12…` → `o/r#12`, as a `github-pr` source names a PR.
#[must_use]
pub fn pr_key(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let (owner, repo, pull, n) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let n: String = n.chars().take_while(char::is_ascii_digit).collect();
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (pull == "pull" && ok(owner) && ok(repo) && !n.is_empty())
        .then(|| format!("{owner}/{repo}#{n}"))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Sources {
    items: Vec<SourceRow>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SourceRow {
    name: String,
    kind: String,
    enabled: Option<bool>,
    config: Map<String, Value>,
}

/// The call that makes `desktop-prs` follow `url`, given `source.list`'s result: add the source,
/// or add the PR to its `prs`. None when it already follows it or `url` is not a GitHub PR.
#[must_use]
pub fn follow_call(sources: &Value, url: &str) -> Option<Call> {
    let key = pr_key(url)?;
    let list: Sources = serde_json::from_value(sources.clone()).unwrap_or_default();
    let Some(mine) = list.items.into_iter().find(|s| s.name == SOURCE) else {
        return Some(Call::new(
            "source.add",
            json!({"name": SOURCE, "kind": "github-pr", "config": {"mine": false, "prs": [key]}}),
            "",
        ));
    };
    let mut config = mine.config;
    let mut prs: Vec<Value> = config
        .get("prs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if prs.iter().any(|p| p.as_str() == Some(key.as_str())) {
        return None;
    }
    prs.push(Value::String(key));
    config.insert("prs".into(), Value::Array(prs));
    Some(Call::new(
        "source.set",
        json!({"source": SOURCE, "config": config}),
        "",
    ))
}

/// The sources that read a task's PR, by name: those for the person's own PRs, which ask for it
/// too, and the desktop's own, which may have failed to read it.
#[must_use]
pub fn readers(sources: &Value) -> Vec<String> {
    let list: Sources = serde_json::from_value(sources.clone()).unwrap_or_default();
    list.items
        .into_iter()
        .filter(|s| s.kind == "github-pr" && s.enabled != Some(false))
        .filter(|s| {
            s.name == SOURCE || s.config.get("mine").and_then(Value::as_bool) != Some(false)
        })
        .map(|s| s.name)
        .collect()
}

/// One poll of `source` now, so the status is there to read.
#[must_use]
pub fn poll_call(source: &str) -> Call {
    Call::new("source.poll", json!({"source": source}), "")
}

#[cfg(test)]
mod tests;
