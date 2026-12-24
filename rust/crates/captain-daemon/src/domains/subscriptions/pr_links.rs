//! PR auto-attach (§12, #105): which PRs are a task's own.

use std::sync::Arc;

use captain_core::domains::asks::DismissParams;
use captain_core::domains::tasks::{LogParams, TaskPatch, UpdateParams};
use captain_core::domains::wiki::{ArtifactAddParams, ArtifactListParams};
use captain_core::{
    AddWatchParams, AskKind, AskListParams, AskState, Core, CreateAskParams, Task, TaskIntent,
    Watch,
};
use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::service::Observed;
use crate::domain::BoxFuture;
use crate::domains::git::worktrees::after_prefix;
use crate::run_control::short_id;
use crate::store::Store;

/// Ends the first line of the card about a PR that was closed.
const CLOSED: &str = " was closed without merging; the task is blocked.";

/// `https://github.com/o/r/pull/12` and friends in free text → (`o/r#12`, url), first URL per PR
/// kept in order of first appearance, last URL wins (as TS's Map did).
#[must_use]
pub fn prs_in(text: &str) -> Vec<(String, String)> {
    const PREFIX: &str = "https://github.com/";
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at + PREFIX.len()..];
        rest = &rest[at + PREFIX.len()..];
        let name = |s: &str| {
            s.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '-'))
                .unwrap_or(s.len())
        };
        let o = name(tail);
        if o == 0 || !tail[o..].starts_with('/') {
            continue;
        }
        let after_owner = &tail[o + 1..];
        let r = name(after_owner);
        if r == 0 || !after_owner[r..].starts_with("/pull/") {
            continue;
        }
        let digits = &after_owner[r + "/pull/".len()..];
        let n = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        if n == 0 {
            continue;
        }
        let key = format!("{}/{}#{}", &tail[..o], &after_owner[..r], &digits[..n]);
        let url_len = PREFIX.len() + o + 1 + r + "/pull/".len() + n;
        let url = text[text.len() - rest.len() - PREFIX.len()..][..url_len].to_owned();
        if let Some(e) = out.iter_mut().find(|(k, _)| *k == key) {
            e.1 = url;
        } else {
            out.push((key, url));
        }
    }
    out
}

/// Records `url` as the task's `pr` artifact, so `artifact.list` (the desktop's task column, its
/// 资料 page, MCP clients) has it and not only the note. Adding it twice keeps one row. A failure
/// is logged, never fatal: the note already says it.
pub fn record_pr(store: &Store, task_id: &str, url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let p = ArtifactAddParams {
        task_id: task_id.to_owned(),
        kind: "pr".into(),
        ref_: url.to_owned(),
        title: prs_in(url).into_iter().next().map(|(key, _)| key),
        state: None,
    };
    if let Err(e) = store.command_as("system", |c, ctx| c.artifact_add(ctx, &p)) {
        tracing::warn!(task = task_id, url, error = %e, "could not record the PR as an artifact");
    }
}

/// The task whose branch `head` is, by its worktree record, or by the name when it has none.
pub fn task_of_branch(core: &Core, head: &str) -> Result<Option<String>, CaptainError> {
    let known = core.task_of_branch(head)?;
    Ok(known.or_else(|| id_in_branch(head).map(str::to_owned)))
}

/// `captain/t_<32 hex>`, what branches were called before they had readable names → the task id.
fn id_in_branch(head: &str) -> Option<&str> {
    let id = after_prefix(head)?;
    let hex = id.strip_prefix("t_")?;
    (hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(id)
}

/// What a task's agents hear about its PR (§14.4): they handle it, its leader is told.
pub const WAKE_KINDS: [&str; 4] = [
    "pr.ci_failed",
    "pr.changes_requested",
    "pr.conflict",
    "pr.commented",
];

/// The subscription `attach` makes: it names exactly this PR by its item key.
#[must_use]
pub fn is_attach_watch(w: &Watch, key: &str) -> bool {
    w.matcher
        .get("itemKey")
        .and_then(Value::as_object)
        .and_then(|t| t.get("eq"))
        .and_then(Value::as_str)
        == Some(key)
}

/// Starts verification of a task whose PR merged.
pub type VerifyFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<(), CaptainError>> + Send + Sync>;

/// PR auto-attach (§12, #105): a PR becomes its task's when its head branch is the task's
/// (`captain/<task>`, seen by the github-pr source) or when the task's agent opened it. A PR its
/// agent only mentions is not its own. Attaching logs it on the task (Links show it) and subscribes the task to it. Merged
/// moves the task to verify; closed unmerged blocks it and asks the person. All code, no LLM.
pub struct PrLinks {
    store: Arc<Store>,
    verify: Option<VerifyFn>,
}

impl std::fmt::Debug for PrLinks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrLinks").finish_non_exhaustive()
    }
}

fn closed(t: &Task) -> bool {
    matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
}

impl PrLinks {
    #[must_use]
    pub fn new(store: Arc<Store>, verify: Option<VerifyFn>) -> Self {
        Self { store, verify }
    }

    fn task(&self, id: &str) -> Result<Task, CaptainError> {
        Ok(self.store.query(|c| c.task_get(id))?.task.task)
    }

    /// A `source.observed` change: attach a PR on a task's branch; finish tasks whose PR ended.
    pub fn on_observed(&self, o: &Observed) -> Result<(), CaptainError> {
        let data = &o.change.data;
        let url = data.get("url").and_then(Value::as_str).unwrap_or_default();
        let head = data
            .get("headRef")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(own) = self.store.query(|c| task_of_branch(c, head))?
            && self.task(&own).is_ok()
        {
            self.attach(&own, &o.item_key, url, &format!("its branch {head}"))?;
        }
        if matches!(o.change.kind.as_str(), "pr.merged" | "pr.closed") {
            for task_id in self.tasks_of(&o.item_key)? {
                self.finished(&task_id, &o.item_key, url, &o.change.kind)?;
            }
        }
        Ok(())
    }

    /// A run opened a PR itself: it is its task's, whatever its branch is called. A PR it only
    /// mentions is not: that one closing would block the task, and merging would finish it.
    pub fn on_opened(&self, run_id: &str, url: &str) -> Result<(), CaptainError> {
        let Some(task_id) = self.store.query(|c| c.run_get(run_id))?.run.task_id else {
            return Ok(());
        };
        for (key, url) in prs_in(url) {
            self.attach(&task_id, &key, &url, "opened by its agent")?;
        }
        Ok(())
    }

    /// Tasks this PR is attached to: they hold the subscription attach made for it. One an agent
    /// made to follow somebody else's PR does not count.
    pub fn tasks_of(&self, key: &str) -> Result<Vec<String>, CaptainError> {
        Ok(self
            .store
            .query(|c| c.watch_list(None))?
            .into_iter()
            .filter(|w| w.created_by == "system" && is_attach_watch(w, key))
            .filter_map(|w| w.task_id)
            .collect())
    }

    pub fn attach(
        &self,
        task_id: &str,
        key: &str,
        url: &str,
        why: &str,
    ) -> Result<bool, CaptainError> {
        let task = self.task(task_id)?;
        if task.archived_at.is_some() {
            return Ok(false);
        }
        if task.intent == TaskIntent::Done {
            return self.show(&task, key, url, why);
        }
        if closed(&task) {
            return Ok(false);
        }
        if self.tasks_of(key)?.contains(&task.id) {
            return Ok(false);
        }
        let w = AddWatchParams {
            task_id: Some(task.id.clone()),
            source: None,
            matcher: json!({ "kind": { "in": WAKE_KINDS }, "itemKey": { "eq": key } })
                .as_object()
                .cloned()
                .unwrap_or_default(),
            actions: vec![json!({ "do": "wake_run" }), json!({ "do": "wake_leader" })],
            until: Some("task_closed".into()),
        };
        self.store
            .command_as("system", |c, ctx| c.watch_add(ctx, &w))?;
        self.record(&task, key, url, why)?;
        Ok(true)
    }

    fn record(&self, task: &Task, key: &str, url: &str, why: &str) -> Result<(), CaptainError> {
        let log = LogParams {
            id: task.id.clone(),
            kind: "note".into(),
            text: format!(
                "PR attached ({why}): {}",
                if url.is_empty() { key } else { url }
            ),
        };
        self.store
            .command_as("system", |c, ctx| c.task_log(ctx, &log))?;
        record_pr(&self.store, &task.id, url);
        tracing::info!(task = %task.id, pr = key, why, "PR attached");
        Ok(())
    }

    /// A finished task's PR that Captain did not open: `gh` could not, so the person did, and the
    /// task page had no PR at all (exploratory TQ44, 12/23). Shipping looks after it from here, so
    /// it needs no subscription.
    fn show(&self, task: &Task, key: &str, url: &str, why: &str) -> Result<bool, CaptainError> {
        let known = ArtifactListParams {
            task_id: Some(task.id.clone()),
            kind: Some("pr".into()),
            ..ArtifactListParams::default()
        };
        let known = self.store.query(|c| c.artifact_list(&known))?;
        if url.is_empty() || known.iter().any(|a| a.ref_ == url) {
            return Ok(false);
        }
        self.record(task, key, url, why)?;
        Ok(true)
    }

    /// The cards about a PR that was closed, once their task is not on hold any more: the person
    /// decided.
    pub fn retire_closed(&self) -> Result<(), CaptainError> {
        let over = self.store.query(|c| {
            let mut open = c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })?;
            open.retain(|a| {
                let ours = a.author == "system" && a.kind == AskKind::Event;
                let on_hold = |id: &String| {
                    c.task_row(id)
                        .is_ok_and(|t| t.intent == TaskIntent::Blocked)
                };
                ours && a.body.lines().next().is_some_and(|l| l.ends_with(CLOSED))
                    && !a.task_id.as_ref().is_some_and(on_hold)
            });
            Ok(open)
        })?;
        for a in over {
            let p = DismissParams {
                id: a.id,
                reason: Some("its task is not on hold any more".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }

    fn finished(
        &self,
        task_id: &str,
        key: &str,
        url: &str,
        kind: &str,
    ) -> Result<(), CaptainError> {
        let task = self.task(task_id)?;
        if closed(&task) {
            return Ok(());
        }
        let merged = kind == "pr.merged";
        let intent = if merged {
            TaskIntent::Verify
        } else {
            TaskIntent::Blocked
        };
        if task.intent != intent {
            let p = UpdateParams {
                id: task.id.clone(),
                expect_version: task.version,
                patch: TaskPatch {
                    intent: Some(intent),
                    ..TaskPatch::default()
                },
            };
            self.store
                .command_as("system", |c, ctx| c.task_update(ctx, &p))?;
        }
        // Mac mini 12/17: the task sat in verify with no verifier, since only an agent handing
        // over starts one automatically.
        if merged {
            if let Some(verify) = &self.verify {
                let run = verify(task.id.clone());
                let id = task.id.clone();
                tokio::spawn(async move {
                    if let Err(err) = run.await {
                        tracing::warn!(task = %id, error = %err, "could not verify a task whose PR merged");
                    }
                });
            }
        } else {
            let p = CreateAskParams {
                reason: None,
                options: Vec::new(),
                body: format!("PR {key} of task {}{CLOSED}\n{url}", short_id(&task.id)),
                task_id: Some(task.id.clone()),
                run_id: None,
                kind: Some(AskKind::Event),
                route_to: Some("user".into()),
                request_id: None,
            };
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pr_urls_in_free_text() {
        let t = "Opened https://github.com/acme/app/pull/12 (see https://github.com/acme/app/pull/12/files) \
                 and https://github.com/x.y/z-1/pull/3. Not https://github.com/acme/app/issues/4 \
                 nor https://github.com/acme/pull/5.";
        assert_eq!(
            prs_in(t),
            vec![
                (
                    "acme/app#12".into(),
                    "https://github.com/acme/app/pull/12".into()
                ),
                (
                    "x.y/z-1#3".into(),
                    "https://github.com/x.y/z-1/pull/3".into()
                ),
            ]
        );
        assert!(prs_in("nothing").is_empty());
    }

    #[test]
    fn task_branches() {
        let id = format!("t_{}", "a".repeat(32));
        assert_eq!(id_in_branch(&format!("captain/{id}")), Some(id.as_str()));
        assert_eq!(id_in_branch(&format!("quoll/{id}")), Some(id.as_str()));
        assert_eq!(id_in_branch("captain/t_123"), None);
        assert_eq!(id_in_branch("feature/x"), None);
    }
}
