//! Source use cases (§14.3): manage sources and run one poll: fetch, compare with the last snapshot,
//! and commit snapshot plus new changes in one core transaction. Scheduling is the scheduler's;
//! reacting to changes is the subscriptions domain's (it listens to `source.observed` events).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::domains::sources::{
    ObserveParams, ObservedChange, ObservedItem, PollFailedParams, SourceRef,
};
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{
    AddSourceParams, ItemState, PrMoved, SetSourceParams, Source, SourceState, TaskIntent,
};
use captain_protocol::{CaptainError, ErrorCode};
use futures_util::FutureExt;
use futures_util::future::Shared;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::broken::close_card;
use super::failing;
use super::github_pr::{self, Config, PrItem};
use super::known::Before;
use super::pr_status::{PrResult, Sighting, pr_key_of, pr_result, wrote};
use super::reads::Reads;
use super::writers::Writers;
use super::{GhOutput, Polled};
use crate::clock::ms_from_iso;
use crate::domain::{BoxFuture, Call};
use crate::domains::git::cmd::{GhOptions, run_gh};
use crate::domains::subscriptions::answered::waiting_on;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::runtime::Runtime;
use crate::store::Store;

/// A PR seen this recently is not looked up again for an agent. Short: the person merges it, then
/// asks what is left.
const FRESH_MS: i64 = 2_000;
/// How long an agent waits for that second look.
const LOOK_AGAIN: Duration = Duration::from_secs(15);

/// Runs one `gh` call: arguments and stdin.
pub type GhFn = Arc<dyn Fn(Vec<String>, String) -> BoxFuture<'static, GhOutput> + Send + Sync>;

/// The real `gh`, with the host's environment (its login lives in the keychain).
#[must_use]
pub fn real_gh(timeout: Duration) -> GhFn {
    Arc::new(move |args, input| {
        Box::pin(async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = run_gh(
                &args,
                &GhOptions {
                    input: Some(&input),
                    timeout: Some(timeout),
                    ..GhOptions::default()
                },
            )
            .await;
            GhOutput {
                code: out.code,
                stdout: out.stdout,
                stderr: out.stderr,
            }
        })
    })
}

/// Published on the bus after every committed poll (`source.polled` in TS).
#[derive(Debug, Clone)]
pub struct SourcePolled {
    pub source_id: String,
}

/// `source.poll`'s result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PollOutcome {
    pub items: usize,
    pub baseline: bool,
    /// Each change with its `itemKey` last, as TS spreads it.
    pub changes: Vec<Value>,
}

type PollFuture = Shared<BoxFuture<'static, Result<PollOutcome, CaptainError>>>;

pub struct Sources {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    gh: GhFn,
    poll_timeout: Duration,
    in_flight: Mutex<HashMap<String, PollFuture>>,
    pub reads: Reads,
    writers: Writers,
}

impl std::fmt::Debug for Sources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sources").finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemParams {
    pub source: String,
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct PrParams {
    pub pr: String,
}

fn invalid_config(kind: &str, why: &str) -> CaptainError {
    CaptainError::new(
        ErrorCode::Validation,
        format!("invalid {kind} config: {why}"),
    )
    .with_data(serde_json::json!([{ "message": why }]))
}

/// What the polled items say that differs from their snapshots.
fn changes_since(
    polled: &[Polled],
    prev: &BTreeMap<String, ItemState>,
    last_polled_at: Option<&str>,
) -> Result<Vec<ObservedChange>, CaptainError> {
    let mut changes: Vec<ObservedChange> = Vec::new();
    let polled_at = last_polled_at.and_then(ms_from_iso);
    for p in polled {
        let before = prev.get(&p.key);
        if let Some(b) = before
            && p.version.is_some()
            && b.version == p.version
        {
            continue;
        }
        let item: PrItem = serde_json::from_value(p.item.clone())
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        let known = Before {
            reported: before.map(|b| b.seen_keys.clone()).unwrap_or_default(),
            ..Before::new(before.map(|b| &b.snapshot), polled_at)
        };
        for change in github_pr::diff(&known, &item) {
            changes.push(ObservedChange {
                item_key: p.key.clone(),
                old: change.old,
                change: serde_json::to_value(change)
                    .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?,
            });
        }
    }
    Ok(changes)
}

/// Not reported yet, and not history of an item only now followed.
fn is_new(prev: &BTreeMap<String, ItemState>, c: &ObservedChange) -> bool {
    let key = c.change.get("observationKey").and_then(Value::as_str);
    let seen = prev.get(&c.item_key).map(|s| &s.seen_keys);
    !c.old && !seen.is_some_and(|seen| key.is_some_and(|k| seen.iter().any(|x| x == k)))
}

fn with_item_key(change: &Value, item_key: &str) -> Value {
    let mut o = change.as_object().cloned().unwrap_or_default();
    o.insert("itemKey".into(), item_key.into());
    Value::Object(o)
}

impl Sources {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, gh: GhFn, poll_timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            gh,
            poll_timeout,
            in_flight: Mutex::new(HashMap::new()),
            reads: Reads::default(),
            writers: Writers::default(),
        })
    }

    #[must_use]
    pub(super) fn now_ms(&self) -> i64 {
        self.rt.clock.now_ms()
    }

    pub(super) fn home(&self) -> &Path {
        &self.rt.config.home
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn add(&self, call: &Call, p: &AddSourceParams) -> Result<Source, CaptainError> {
        let cfg = Value::Object(p.config.clone().unwrap_or_default());
        Config::parse(&cfg).map_err(|e| invalid_config(p.kind.as_str(), &e))?;
        Ok(self
            .store
            .command(call, |c, ctx| c.source_add(ctx, p))?
            .source)
    }

    pub fn set(&self, call: &Call, p: &SetSourceParams) -> Result<Source, CaptainError> {
        if let Some(cfg) = &p.config {
            let s = self.store.query(|c| c.source_get(&p.source))?;
            Config::parse(&Value::Object(cfg.clone()))
                .map_err(|e| invalid_config(s.kind.as_str(), &e))?;
        }
        Ok(self
            .store
            .command(call, |c, ctx| c.source_set(ctx, p))?
            .source)
    }

    pub fn remove(&self, call: &Call, p: &SourceRef) -> Result<Value, CaptainError> {
        let id = self.store.query(|c| c.source_get(&p.source))?.id;
        let out = self.store.command(call, |c, ctx| c.source_remove(ctx, p))?;
        if !call.opts.dry_run {
            self.reads.forget(&id);
        }
        serde_json::to_value(out).map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
    }

    pub fn list(&self) -> Result<Vec<Source>, CaptainError> {
        self.store.query(captain_core::Core::source_list)
    }

    /// `source.pr`. An agent repeats the answer to the person, who may have merged the PR a minute
    /// ago: Captain told them to go and merge four that were merged (real use, 12/23). So for an
    /// agent an open PR is looked up again first. The app and the CLI ask often and get the last
    /// poll's answer at once.
    pub async fn pr_for(
        self: &Arc<Self>,
        call: &Call,
        input: &str,
    ) -> Result<PrResult, CaptainError> {
        let known = self.pr(input)?;
        let open = known.status.as_ref().is_some_and(|s| s.state == "OPEN");
        let at = known.polled_at.as_deref().and_then(ms_from_iso);
        let old = at.is_none_or(|t| self.rt.clock.now_ms() - t > FRESH_MS);
        let Some(source) = known.source.as_deref().filter(|_| open && old) else {
            return Ok(known);
        };
        if call.caller.run.is_none() {
            return Ok(known);
        }
        // A failed or slow look leaves the old answer, which says how old it is.
        match tokio::time::timeout(LOOK_AGAIN, self.poll(source, false)).await {
            Ok(Ok(_)) => self.pr(input),
            _ => Ok(known),
        }
    }

    /// What the github-pr sources last saw of one PR. Reads only; never calls GitHub.
    pub fn pr(&self, input: &str) -> Result<PrResult, CaptainError> {
        let key = pr_key_of(input).ok_or_else(|| {
            CaptainError::new(
                ErrorCode::Validation,
                format!("not a PR: {input} (want owner/repo#12 or its URL)"),
            )
        })?;
        let (seen, waits) = self.store.query(|c| {
            let mut seen = Vec::new();
            for source in c.source_list()? {
                if let Some(it) = c.source_items(&source.id)?.remove(&key) {
                    seen.push(Sighting {
                        source: source.name.clone(),
                        source_state: source.state.as_str().to_owned(),
                        source_error: source.last_error.clone(),
                        polled_at: it.polled_at,
                        snapshot: it.snapshot,
                    });
                }
            }
            Ok((seen, waiting_on(c, &key)?))
        })?;
        let mut out = pr_result(&key, &seen, &self.rt.clock.now_iso());
        // "Both can be merged", 28 s after two colleagues had written on it (real Claude, 12/26).
        if !waits.is_empty() && out.status.as_ref().is_some_and(|s| s.state == "OPEN") {
            out.summary = format!("{} {}", out.summary, wrote(&waits));
        }
        Ok(out)
    }

    /// One poll now. Concurrent polls of one source share the same run; a dry run never commits.
    pub fn poll(
        self: &Arc<Self>,
        source_ref: &str,
        dry_run: bool,
    ) -> BoxFuture<'static, Result<PollOutcome, CaptainError>> {
        let source = match self.store.query(|c| c.source_get(source_ref)) {
            Ok(s) => s,
            Err(e) => return Box::pin(async move { Err(e) }),
        };
        if dry_run {
            return Box::pin(Arc::clone(self).poll_once(source, true));
        }
        let mut flights = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = flights.get(&source.id) {
            return Box::pin(running.clone());
        }
        let me = Arc::clone(self);
        let id = source.id.clone();
        let key = id.clone();
        let fut: BoxFuture<'static, Result<PollOutcome, CaptainError>> = Box::pin(async move {
            let out = Arc::clone(&me).poll_once(source, false).await;
            if let Err(e) = &out {
                me.reads.failed(&id, &e.body.message);
            }
            me.in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            out
        });
        let shared = fut.shared();
        flights.insert(key, shared.clone());
        drop(flights);
        Box::pin(shared)
    }

    /// What the source saw last, that by itself, and the tasks' PRs.
    fn known(&self, source: &Source) -> Result<Known, CaptainError> {
        let prev = self.store.query(|c| c.source_items(&source.id))?;
        let previous = (prev.iter())
            .map(|(k, v)| (k.clone(), v.snapshot.clone()))
            .collect();
        Ok((prev, previous, self.store.query(task_prs)?))
    }

    /// Gives the PRs we know the names their renamed repositories have now. The person's config may
    /// go on naming one by its old name.
    fn follow(
        &self,
        moved: &[PrMoved],
        prev: &BTreeMap<String, ItemState>,
        task_prs: &[TaskPr],
    ) -> Result<bool, CaptainError> {
        let ours =
            |m: &&PrMoved| prev.contains_key(&m.from) || task_prs.iter().any(|p| p.key == m.from);
        let ours: Vec<PrMoved> = moved.iter().filter(ours).cloned().collect();
        if ours.is_empty() {
            return Ok(false);
        }
        tracing::info!(prs = ?ours, "a repository has another name");
        (self.store).command_as("system", |c, ctx| c.prs_moved(ctx, &ours))?;
        Ok(true)
    }

    async fn poll_once(
        self: Arc<Self>,
        source: Source,
        dry_run: bool,
    ) -> Result<PollOutcome, CaptainError> {
        let mut cfg = Config::parse(&Value::Object(source.config.clone()))
            .map_err(|e| invalid_config(source.kind.as_str(), &e))?;
        let (mut prev, mut previous, mut task_prs) = self.known(&source)?;
        if cfg.mine {
            let unseen = task_prs.iter().filter(|p| !prev.contains_key(&p.key));
            cfg.prs
                .extend(unseen.take(ASK_AT_ONCE).map(|p| p.key.clone()));
        }
        let refs = github_pr::refs_to_follow(&cfg, &previous);
        let (args, input) = github_pr::gh_request(&cfg, &refs);
        let out = tokio::time::timeout(self.poll_timeout, (self.gh)(args, input))
            .await
            .map_err(|_| CaptainError::new(ErrorCode::Internal, "This operation was aborted"))?;
        let answer = github_pr::parse_response(&out, &cfg, &refs)
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e))?;
        if !answer.errors.is_empty() {
            tracing::warn!(
                source = source.name,
                errors = answer.errors.join("; "),
                "GitHub left out part of the answer"
            );
        }
        if !dry_run && self.follow(&answer.moved, &prev, &task_prs)? {
            (prev, previous, task_prs) = self.known(&source)?;
        }
        let polled = answer.items;
        let mut changes = changes_since(&polled, &prev, source.last_polled_at.as_deref())?;
        for c in &mut changes {
            let kind = c.change.get("kind").and_then(Value::as_str);
            c.old |= matches!(kind, Some("pr.merged" | "pr.closed"))
                && !prev.contains_key(&c.item_key)
                && task_prs.iter().any(|p| p.key == c.item_key && p.reopened);
        }
        let baseline = source.last_polled_at.is_none();
        let new = changes.iter_mut().filter(|c| !baseline && is_new(&prev, c));
        let now = self.rt.clock.now_ms();
        self.writers
            .check(&self.gh, self.poll_timeout, now, &cfg.trusted_logins, new)
            .await;
        let new = changes.iter_mut().filter(|c| !baseline && is_new(&prev, c));
        failing::name(&self.gh, self.poll_timeout, new).await;
        if dry_run {
            let fresh = changes
                .iter()
                .filter(|c| !baseline && is_new(&prev, c))
                .map(|c| with_item_key(&c.change, &c.item_key))
                .collect();
            return Ok(PollOutcome {
                items: polled.len(),
                baseline,
                changes: fresh,
            });
        }
        self.reads.answered(&source.id, answer.missing);
        // Once it has ended it is no longer asked for, and what it ended as must stay readable.
        let mut keep = answer.refused;
        keep.extend(
            previous
                .iter()
                .filter(|(_, s)| s.get("state").and_then(Value::as_str) != Some("OPEN"))
                .filter(|(k, _)| task_prs.iter().any(|p| p.key == *k))
                .map(|(k, _)| k.clone()),
        );
        let params = ObserveParams {
            source: source.id.clone(),
            items: polled
                .iter()
                .map(|p| ObservedItem {
                    key: p.key.clone(),
                    snapshot: p.item.clone(),
                    version: p.version.clone(),
                })
                .collect(),
            changes,
            keep,
        };
        let out = self
            .store
            .command_as(&format!("source:{}", source.id), |c, ctx| {
                c.source_observe(ctx, &params)
            })?;
        close_card(&self.store, &source);
        self.rt.bus.emit(&SourcePolled {
            source_id: source.id.clone(),
        });
        Ok(PollOutcome {
            items: polled.len(),
            baseline: out.baseline,
            changes: out
                .fresh
                .iter()
                .map(|c| with_item_key(&c.change, &c.item_key))
                .collect(),
        })
    }

    /// A failed poll: recorded on the source; the scheduler decides on backoff and asks.
    pub fn failed(
        &self,
        source_ref: &str,
        error: &str,
        state: SourceState,
    ) -> Result<Source, CaptainError> {
        tracing::warn!(
            source = source_ref,
            state = state.as_str(),
            error,
            "source poll failed"
        );
        let p = PollFailedParams {
            source: source_ref.to_owned(),
            error: error.to_owned(),
            state,
        };
        Ok(self
            .store
            .command_as("system", |c, ctx| c.source_poll_failed(ctx, &p))?
            .source)
    }
}

/// One request holds this many unseen task PRs at most; the next poll takes the rest.
const ASK_AT_ONCE: usize = 50;

/// Whether a source that reads the person's PRs has yet to see a PR of a task.
pub(super) fn waits_for_a_look(
    c: &captain_core::Core,
    source: &Source,
) -> Result<bool, CaptainError> {
    let mine = source.config.get("mine").and_then(Value::as_bool);
    if mine == Some(false) {
        return Ok(false);
    }
    let seen = c.source_items(&source.id)?;
    Ok(task_prs(c)?.iter().any(|p| !seen.contains_key(&p.key)))
}

type Known = (
    BTreeMap<String, ItemState>,
    Vec<(String, Value)>,
    Vec<TaskPr>,
);

/// A PR that Captain attached to a task.
struct TaskPr {
    key: String,
    /// Its task is open, so an ending nobody saw happen may be from an earlier round of it: shown,
    /// but it must not end this round too.
    reopened: bool,
}

/// Newest first. Each is asked for by name until a poll has seen it: one that ended before that, or
/// that another login opened, is never in "my open PRs". The PR stacked on a subtask's stayed
/// behind for that (Mac mini 12/22), and the task page could never say how its PR stood (12/23).
fn task_prs(c: &captain_core::Core) -> Result<Vec<TaskPr>, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    if prs.is_empty() {
        return Ok(Vec::new());
    }
    let tasks = c.task_nodes()?;
    let reopened = |task: &str| {
        let Some(t) = tasks.get(task).map(|n| &n.task) else {
            return false;
        };
        !matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
            && !c.is_pr_unit(t).unwrap_or(false)
    };
    Ok(prs
        .iter()
        // One an agent noted may be anybody's; following it would bring the person its news.
        .filter(|a| a.created_by == "system")
        .flat_map(|a| {
            let reopened = reopened(&a.task_id);
            prs_in(&a.ref_)
                .into_iter()
                .map(move |(key, _)| TaskPr { key, reopened })
        })
        .collect())
}
