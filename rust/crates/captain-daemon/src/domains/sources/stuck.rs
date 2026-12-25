//! A check that could not run is not a check that failed. The Mac that tests our PRs had no room
//! left, said `error` and not `failure`, and each PR became a card of its own (Luke, 12/25); an
//! agent sent after it would have found nothing to fix. So such a result is held back for a while:
//! mostly the check runs again. When it does not, it is reported as `pr.ci_stuck`, which wakes no
//! agent (`subscriptions/service/stuck.rs`).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use captain_core::ObservedChange;
use serde_json::Value;

pub const CI_STUCK: &str = "pr.ci_stuck";
/// The observation key of it, before the commit.
const KEY: &str = "ci_stuck@";

/// Since when the red PRs of each source are only stuck, in ms. A restart begins anew.
#[derive(Debug, Default)]
pub struct Stuck {
    since: Mutex<HashMap<(String, String), i64>>,
}

impl Stuck {
    /// Of the red PRs in `changes`: drops those stuck for less than `wait_ms`, and turns the
    /// others that are into [`CI_STUCK`].
    pub fn hold(&self, source: &str, now: i64, wait_ms: i64, changes: &mut Vec<ObservedChange>) {
        let mut since = self.since.lock().unwrap_or_else(PoisonError::into_inner);
        let mut still = HashMap::new();
        changes.retain_mut(|c| {
            let text = |k: &str| c.change.get(k).and_then(Value::as_str);
            if text("kind") != Some("pr.ci_failed") {
                return true;
            }
            let data = |k: &str| c.change.pointer(&format!("/data/{k}"));
            let sha = data("sha").and_then(Value::as_str).unwrap_or_default();
            let (id, key) = (format!("{}@{sha}", c.item_key), format!("{KEY}{sha}"));
            let known = since.get(&(source.to_owned(), id.clone())).copied();
            // Without names GitHub did not answer: what it said before stands.
            if data("stuck").is_none() && (data("failing").is_some() || known.is_none()) {
                return true;
            }
            let from = known.unwrap_or(now);
            still.insert((source.to_owned(), id), from);
            if data("stuck").is_none() || now - from < wait_ms {
                return false;
            }
            if let Some(o) = c.change.as_object_mut() {
                let said = format!("PR {}: its checks could not run", c.item_key);
                o.insert("kind".into(), CI_STUCK.into());
                o.insert("observationKey".into(), key.into());
                o.insert("summary".into(), said.into());
            }
            true
        });
        since.retain(|(s, _), _| s != source);
        since.extend(still);
    }
}

/// Whether the last word on the checks of an open PR's newest commit is that they could not run.
#[must_use]
pub fn is_stuck(snapshot: &Value, reported: &[String]) -> bool {
    let text = |k: &str| snapshot.get(k).and_then(Value::as_str);
    let last = reported.iter().rfind(|k| k.starts_with("ci_"));
    text("state") == Some("OPEN")
        && last.and_then(|k| k.strip_prefix(KEY)) == text("headSha")
        && last.is_some()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn red(sha: &str, data: &Value) -> ObservedChange {
        let mut all = json!({"sha": sha});
        for (k, v) in data.as_object().into_iter().flatten() {
            all[k] = v.clone();
        }
        ObservedChange {
            item_key: "acme/app#1".into(),
            old: false,
            change: json!({"kind": "pr.ci_failed", "observationKey": format!("ci_failed@{sha}"), "data": all}),
        }
    }

    #[test]
    fn a_check_that_cannot_run_is_told_only_when_it_lasts() {
        let s = Stuck::default();
        let stuck = json!({"failing": ["mac"], "stuck": "no room"});
        let told = |now: i64, sha: &str, data: &Value| {
            let mut c = vec![red(sha, data)];
            s.hold("gh", now, 100, &mut c);
            c.pop()
                .map(|c| c.change["kind"].as_str().unwrap_or_default().to_owned())
        };
        assert_eq!(told(0, "a", &stuck), None);
        // GitHub did not say which checks.
        assert_eq!(told(50, "a", &json!({})), None);
        assert_eq!(told(100, "a", &stuck).as_deref(), Some(CI_STUCK));
        // It ran again, and a test failed.
        let failed = json!({"failing": ["mac"]});
        assert_eq!(told(110, "a", &failed).as_deref(), Some("pr.ci_failed"));
        // A new commit waits anew, and so does the old one after it.
        assert_eq!(told(120, "b", &stuck), None);
        assert_eq!(told(130, "a", &stuck), None);
        assert_eq!(told(140, "c", &json!({})).as_deref(), Some("pr.ci_failed"));
    }

    #[test]
    fn it_is_over_with_any_newer_word() {
        let snap = |state: &str, sha: &str| json!({"state": state, "headSha": sha});
        let keys = |all: &[&str]| all.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        let stuck = keys(&["ci_stuck@a", "comment@1"]);
        assert!(is_stuck(&snap("OPEN", "a"), &stuck));
        assert!(!is_stuck(&snap("MERGED", "a"), &stuck));
        assert!(!is_stuck(&snap("OPEN", "b"), &stuck));
        for word in ["ci_passed@a", "ci_failed@a"] {
            assert!(!is_stuck(&snap("OPEN", "a"), &keys(&["ci_stuck@a", word])));
        }
        assert!(!is_stuck(&json!({"state": "OPEN"}), &[]));
    }
}
