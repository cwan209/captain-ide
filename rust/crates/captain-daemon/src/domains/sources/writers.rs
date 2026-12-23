//! Who may wake an agent with a comment: those who could push the change themselves. GitHub says
//! so on a review but not on a comment, where it only names a relation to the repository, and an
//! organization member or a collaborator may only be able to read it. So each is looked up once
//! when they say something new, and the answer is kept for a short time.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use captain_core::ObservedChange;
use futures_util::future::join_all;
use serde_json::Value;

use super::github_pr::may_only_read;
use super::service::GhFn;

/// Long enough that a lively discussion costs one request per person, short enough that somebody
/// who lost their access is not trusted for long.
const KEEP_MS: i64 = 5 * 60 * 1000;

type Who = (String, String);

#[derive(Debug, Default)]
pub struct Writers(Mutex<HashMap<Who, (bool, i64)>>);

impl Writers {
    /// Trusts those of `changes` whose author can push, or is one of `named`.
    pub async fn check<'a>(
        &self,
        gh: &GhFn,
        timeout: Duration,
        now: i64,
        named: &[String],
        changes: impl Iterator<Item = &'a mut ObservedChange>,
    ) {
        let mut asked: Vec<(Who, &mut ObservedChange)> =
            changes.filter_map(|c| Some((unsure(c)?, c))).collect();
        let people: HashSet<Who> = asked.iter().map(|(who, _)| who.clone()).collect();
        let can = join_all(people.into_iter().map(|who| async {
            if named.contains(&who.1) {
                return Some(who);
            }
            self.can_push(gh, timeout, now, who).await
        }))
        .await;
        let can: HashSet<Who> = can.into_iter().flatten().collect();
        for (who, c) in &mut asked {
            if can.contains(who)
                && let Some(data) = c.change.get_mut("data").and_then(Value::as_object_mut)
            {
                data.insert("trusted".into(), true.into());
            }
        }
    }

    /// `who`, when they can push.
    async fn can_push(&self, gh: &GhFn, timeout: Duration, now: i64, who: Who) -> Option<Who> {
        let known = {
            let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            kept.retain(|_, (_, at)| now - *at < KEEP_MS);
            kept.get(&who).map(|(can, _)| *can)
        };
        if let Some(can) = known {
            return can.then_some(who);
        }
        let (repo, login) = &who;
        // It becomes part of a path. A bot's login has brackets: it needs `trustedLogins`.
        if !login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        let path = format!("repos/{repo}/collaborators/{login}/permission");
        let out = tokio::time::timeout(timeout, gh(vec!["api".into(), path], String::new())).await;
        let said = out
            .ok()
            .filter(|o| o.code == 0)
            .and_then(|o| serde_json::from_str::<Value>(&o.stdout).ok())
            .and_then(|v| v.get("permission")?.as_str().map(str::to_owned));
        let Some(said) = said else {
            // Not kept: the next thing they say asks again.
            tracing::warn!(
                repo,
                login,
                "GitHub did not say whether a commenter can push"
            );
            return None;
        };
        // `maintain` is told as `write`, and `triage` as `read`.
        let can = matches!(said.as_str(), "admin" | "write");
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(who.clone(), (can, now));
        can.then_some(who)
    }
}

/// The author of a comment, when their relation to the repository leaves it open.
fn unsure(c: &ObservedChange) -> Option<Who> {
    let data = c.change.get("data")?;
    let text = |k: &str| data.get(k).and_then(Value::as_str);
    let open = c.change.get("kind")?.as_str()? == "pr.commented"
        && data.get("trusted") == Some(&Value::Bool(false))
        && may_only_read(text("association")?)
        // On a review GitHub has said it already.
        && c.change.get("observationKey")?.as_str()?.starts_with("comment@");
    open.then_some((text("repo")?.to_owned(), text("author")?.to_owned()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::super::GhOutput;
    use super::*;

    fn said(key: &str, author: &str, association: &str) -> ObservedChange {
        ObservedChange {
            item_key: "acme/app#1".into(),
            old: false,
            change: json!({"kind": "pr.commented", "observationKey": key, "data":
                {"repo": "acme/app", "author": author, "association": association, "trusted": false}}),
        }
    }

    /// Answers that writer-* can push, reader-* can read, and fails for the rest.
    fn gh(calls: &Arc<AtomicUsize>) -> GhFn {
        let calls = Arc::clone(calls);
        Arc::new(move |args, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                let answer = |p: &str| GhOutput {
                    code: 0,
                    stdout: json!({"permission": p}).to_string(),
                    stderr: String::new(),
                };
                match args[1].strip_prefix("repos/acme/app/collaborators/") {
                    Some(p) if p.starts_with("writer") => answer("write"),
                    Some(p) if p.starts_with("reader") => answer("read"),
                    _ => GhOutput {
                        code: 1,
                        stdout: json!({"message": "Must have push access"}).to_string(),
                        stderr: "gh: HTTP 403".into(),
                    },
                }
            })
        })
    }

    async fn trusted(w: &Writers, gh: &GhFn, now: i64, who: &[(&str, &str, &str)]) -> Vec<bool> {
        let mut all: Vec<_> = who.iter().map(|(k, a, r)| said(k, a, r)).collect();
        let named = ["helper".to_owned()];
        w.check(gh, Duration::from_secs(1), now, &named, all.iter_mut())
            .await;
        all.iter()
            .map(|c| c.change["data"]["trusted"] == json!(true))
            .collect()
    }

    #[tokio::test]
    async fn only_who_can_push_is_trusted_and_nobody_when_github_does_not_say() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (w, gh) = (Writers::default(), gh(&calls));
        let who = [
            ("comment@1", "writer-a", "MEMBER"),
            ("comment@2", "reader-b", "COLLABORATOR"),
            ("comment@3", "nobody-knows", "MEMBER"),
            ("comment@4", "helper", "MEMBER"),
            // Never asked about: a stranger, a review, a login that would change the path.
            ("comment@5", "writer-c", "NONE"),
            ("review@6", "writer-d", "MEMBER"),
            ("comment@7", "writer/../x", "MEMBER"),
        ];
        assert_eq!(
            trusted(&w, &gh, 0, &who).await,
            [true, false, false, true, false, false, false]
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn an_answer_is_kept_for_a_while_a_failure_is_not() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (w, gh) = (Writers::default(), gh(&calls));
        let a = [
            ("comment@1", "writer-a", "MEMBER"),
            ("comment@2", "writer-a", "MEMBER"),
        ];
        assert_eq!(trusted(&w, &gh, 0, &a).await, [true, true]);
        assert_eq!(trusted(&w, &gh, KEEP_MS - 1, &a).await, [true, true]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        trusted(&w, &gh, KEEP_MS, &a).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let x = [("comment@3", "nobody-knows", "MEMBER")];
        trusted(&w, &gh, KEEP_MS, &x).await;
        trusted(&w, &gh, KEEP_MS, &x).await;
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
