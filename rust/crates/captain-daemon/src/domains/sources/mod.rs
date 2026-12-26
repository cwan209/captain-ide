//! Sources (TECH_DESIGN §14.2–14.3): things the daemon polls, kept as snapshots, compared into typed
//! changes. A kind fetches a full list and says how items are keyed and compared; schedule, dedupe
//! and baseline are the generic layer's. Reacting to changes is the subscriptions domain's.

mod broken;
pub mod defaults;
pub mod failing;
pub mod github_pr;
mod known;
pub(crate) mod pace;
pub mod pr_checks;
mod pr_named;
pub mod pr_status;
pub mod reads;
pub mod scheduler;
pub mod service;
mod writers;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::sources::SourceRef;
use captain_core::domains::tasks::IdParams;
use captain_core::{AddSourceParams, AskKind, CreateAskParams, SetSourceParams};
use captain_protocol::CaptainError;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::subscriptions::task_prs;
use crate::runtime::Runtime;
use crate::store::Store;
use scheduler::SourceScheduler;
use service::{GhFn, ItemParams, PrParams, Sources, real_gh};

/// A typed change one poll found (protocol `ChangeSchema`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub kind: String,
    /// Same key, same fact: reported once per item.
    pub observation_key: String,
    pub summary: String,
    pub data: Map<String, Value>,
    /// History of an item only now followed: remembered, not reported.
    #[serde(skip)]
    pub old: bool,
}

/// One item a poll returned.
#[derive(Debug, Clone, PartialEq)]
pub struct Polled {
    pub key: String,
    pub item: Value,
    /// Fast path: same version as last time → no detailed comparison.
    pub version: Option<String>,
}

/// What one `gh` call printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GhOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// The `source.*` methods, the poll scheduler and the first-start GitHub watch.
pub struct SourcesDomain {
    rt: Arc<Runtime>,
    pub service: Arc<Sources>,
    scheduler: Arc<SourceScheduler>,
    /// `Some(marker)`: add `gh-mine` on first start.
    seed: Option<PathBuf>,
}

impl std::fmt::Debug for SourcesDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourcesDomain").finish_non_exhaustive()
    }
}

impl SourcesDomain {
    /// `gh`: `None` is the real one. A broken source raises one ask for the person.
    #[must_use]
    pub fn new(rt: &Arc<Runtime>, store: &Arc<Store>, gh: Option<GhFn>) -> Arc<Self> {
        let timeout = Duration::from_secs(60);
        let service = Sources::new(
            Arc::clone(rt),
            Arc::clone(store),
            gh.unwrap_or_else(|| real_gh(timeout)),
            timeout,
        );
        let asks_store = Arc::clone(store);
        let scheduler = SourceScheduler::new(
            Arc::clone(&service),
            Box::new(move |source, error| {
                let p = CreateAskParams {
                    goes_on_with: None,
                    reason: None,
                    options: Vec::new(),
                    body: defaults::broken_source_ask(source, error),
                    task_id: None,
                    run_id: None,
                    kind: Some(AskKind::Event),
                    route_to: Some("user".into()),
                    request_id: None,
                };
                let actor = broken::actor(source);
                if let Err(err) = asks_store.command_as(&actor, |c, ctx| c.ask_create(ctx, &p)) {
                    tracing::warn!(error = %err, "could not ask about a broken source");
                }
            }),
            Box::new(rand::random::<f64>),
        );
        let cfg = &rt.config;
        let default_home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".captain"));
        let seed = defaults::github_watch(
            cfg.test,
            cfg.var("CAPTAIN_GITHUB_WATCH"),
            &cfg.home,
            default_home.as_deref(),
        )
        .then(|| cfg.home.join("sources.seeded"));
        Arc::new(Self {
            rt: Arc::clone(rt),
            service,
            scheduler,
            seed,
        })
    }
}

#[derive(Debug, serde::Deserialize)]
struct Empty {}

impl Domain for SourcesDomain {
    fn name(&self) -> &'static str {
        "sources"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let s = Arc::clone(&self.service);
        reg.sync("source.add", move |p: AddSourceParams, call: &Call| {
            Ok(serde_json::json!({ "source": s.add(call, &p)? }))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("source.list", move |_: Empty, _: &Call| {
            Ok(serde_json::json!({ "items": s.list()? }))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("source.set", move |p: SetSourceParams, call: &Call| {
            Ok(serde_json::json!({ "source": s.set(call, &p)? }))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("source.remove", move |p: SourceRef, call: &Call| {
            s.remove(call, &p)
        })?;
        let s = Arc::clone(&self.service);
        reg.method("source.poll", move |p: SourceRef, call: Call| {
            s.poll(&p.source, call.opts.dry_run)
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("source.item", move |p: ItemParams, _: &Call| {
            s.store().query(|c| c.source_item(&p.source, &p.key))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("task.prs", move |p: IdParams, _: &Call| {
            s.store()
                .query(|c| task_prs::task_prs(c, &p.id, &|key| s.reads.why(key)))
        })?;
        let s = Arc::clone(&self.service);
        reg.method("source.pr", move |p: PrParams, call: Call| {
            let s = Arc::clone(&s);
            Box::pin(async move { s.pr_for(&call, &p.pr).await })
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            if let Some(marker) = &self.seed {
                defaults::seed_github_watch(self.service.store(), marker);
            }
            self.scheduler.start(&self.rt.bus);
            Ok(())
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.scheduler.stop();
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests;

/// Sources and subscriptions built over the task domains, in start order: subscriptions (with PR
/// links) listen before the first poll can report anything.
#[derive(Debug, Clone)]
pub struct WatchDomains {
    pub subscriptions: Arc<crate::domains::subscriptions::SubscriptionsDomain>,
    pub sources: Arc<SourcesDomain>,
}

impl WatchDomains {
    /// `gh`: `None` is the real one.
    #[must_use]
    pub fn build(
        rt: &Arc<Runtime>,
        store: &Arc<Store>,
        tasks: &crate::domains::wiring::TaskDomains,
        gh: Option<GhFn>,
    ) -> Self {
        use crate::domains::subscriptions::pr_links::{PrLinks, VerifyFn};
        use crate::domains::subscriptions::service::{HeadOf, SubsConfig, Subscriptions};
        let asks = Arc::clone(&tasks.asks);
        let worktrees = Arc::clone(&tasks.worktrees);
        let head_of: HeadOf = Arc::new(move |task_id| {
            let w = Arc::clone(&worktrees);
            Box::pin(async move { w.head(&task_id).await.ok().flatten() })
        });
        let service = Subscriptions::new(
            Arc::clone(rt),
            Arc::clone(store),
            SubsConfig::from(&rt.config),
            Box::new(move |task_id| asks.leader_for(task_id).ok().flatten()),
            Some(head_of),
        );
        let worktrees = Arc::clone(&tasks.worktrees);
        let _ = service
            .solved_below
            .set(Arc::new(move |task_id: String, base: String| {
                let w = Arc::clone(&worktrees);
                Box::pin(async move { w.solved_below(&task_id, &base).await })
            }));
        // Same switch as an agent's hand-over.
        let verify: Option<VerifyFn> = tasks.verify.auto().then(|| {
            let v = Arc::clone(&tasks.verify);
            let f: VerifyFn = Arc::new(move |task_id| {
                let v = Arc::clone(&v);
                Box::pin(
                    async move { v.verify_or_tell(&task_id, "pull request").await.map(|_| ()) },
                )
            });
            f
        });
        let links = Arc::new(PrLinks::new(Arc::clone(store), verify));
        Self {
            subscriptions: crate::domains::subscriptions::SubscriptionsDomain::new(
                rt, service, links,
            ),
            sources: SourcesDomain::new(rt, store, gh),
        }
    }

    #[must_use]
    pub fn domains(&self) -> Vec<Arc<dyn Domain>> {
        vec![
            Arc::clone(&self.subscriptions) as Arc<dyn Domain>,
            Arc::clone(&self.sources) as Arc<dyn Domain>,
        ]
    }
}
