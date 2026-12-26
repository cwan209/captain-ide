//! The Captain domain (§11): the `captain.*` methods over [`Captain`].

pub mod chat;
pub mod checkpoint;
pub mod digest;
pub mod news;
pub mod pr_words;
pub mod prompt_rev;
pub mod service;
pub mod skills;

use std::sync::Arc;

use captain_core::CaptainHistoryParams;
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::json;

pub(super) use service::pr_awaited::is_waited_for;
pub(super) use service::pr_list::{is_listed, prs_at_hand};
pub use service::{
    Captain, CaptainOptions, MergeWhenDone, Mode, PrOrder, ReadPr, captain_policy, drafts_dir,
};

use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::runs::RunsDomain;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Deserialize)]
struct TextParams {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SayParams {
    text: String,
    #[serde(default)]
    pr_list: bool,
}

#[derive(Debug, Deserialize)]
struct RecallParams {
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CheckpointParams {
    note: String,
    rotate: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawParams {
    run_id: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct TerminalParams {
    on: bool,
}

#[derive(Debug, Deserialize)]
struct Empty {}

pub struct CaptainDomain {
    pub captain: Arc<Captain>,
    safe_mode: bool,
}

impl std::fmt::Debug for CaptainDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptainDomain").finish_non_exhaustive()
    }
}

impl CaptainDomain {
    /// Builds Captain on the runs domain and plugs it in as the runs domain's Captain inbox.
    #[must_use]
    pub fn build(
        rt: &Arc<Runtime>,
        store: &Arc<Store>,
        runs: &Arc<RunsDomain>,
        opts: CaptainOptions,
        safe_mode: bool,
    ) -> Arc<Self> {
        let captain = Captain::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&runs.runs),
            opts,
        );
        captain.listen();
        runs.plug_captain(Arc::clone(&captain) as Arc<dyn crate::run_control::CaptainInbox>);
        Arc::new(Self { captain, safe_mode })
    }
}

macro_rules! handler {
    ($reg:expr, $me:expr, $method:literal, |$c:ident, $p:ident : $pt:ty, $call:ident| $body:expr) => {{
        let outer = Arc::clone(&$me.captain);
        $reg.method($method, move |$p: $pt, $call: Call| {
            let $c = Arc::clone(&outer);
            async move { $body }
        })?;
    }};
}

impl Domain for CaptainDomain {
    fn name(&self) -> &'static str {
        "captain"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let c = Arc::clone(&self.captain);
        reg.sync("captain.status", move |_: Empty, _: &Call| c.status())?;
        handler!(reg, self, "captain.send", |c, p: TextParams, _call| {
            let (turn_id, run_id, outcome) = c.send(&p.text).await?;
            Ok::<_, CaptainError>(json!({ "turnId": turn_id, "runId": run_id, "outcome": outcome }))
        });
        handler!(reg, self, "captain.recall", |c, p: RecallParams, _call| c
            .recall(p.text.as_deref())
            .await);
        handler!(reg, self, "captain.say", |c, p: SayParams, call| {
            let Some(run) = &call.caller.run else {
                return Err(CaptainError::new(
                    ErrorCode::Forbidden,
                    "only Quoll may say",
                ));
            };
            if p.pr_list {
                return c.say_pr_list(&run.id, &p.text).await;
            }
            c.say(&run.id, &p.text)
        });
        handler!(reg, self, "captain.readPr", |c, p: ReadPr, call| {
            c.read_pr(call.caller.run.as_ref().map(|r| r.id.as_str()), &p)
                .await
        });
        let c = Arc::clone(&self.captain);
        reg.sync(
            "captain.mergeWhenDone",
            move |p: MergeWhenDone, call: &Call| {
                c.merge_when_done(call.caller.run.as_ref().map(|r| r.id.as_str()), &p)
            },
        )?;
        handler!(reg, self, "captain.pr", |c, p: PrOrder, call| {
            c.pr(call.caller.run.as_ref().map(|r| r.id.as_str()), &p)
                .await
        });
        let c = Arc::clone(&self.captain);
        reg.sync(
            "captain.history",
            move |p: CaptainHistoryParams, _: &Call| c.history(&p),
        )?;
        handler!(reg, self, "captain.raw", |c, p: RawParams, _call| c
            .raw(p.run_id.as_deref(), p.limit)
            .await);
        handler!(
            reg,
            self,
            "captain.terminal",
            |c, p: TerminalParams, _call| c.terminal(p.on).await
        );
        handler!(
            reg,
            self,
            "captain.checkpoint",
            |c, p: CheckpointParams, call| {
                let caller = call.caller.run.as_ref().map(|r| r.id.clone());
                c.checkpoint(caller.as_deref(), &p.note, p.rotate).await
            }
        );
        let c = Arc::clone(&self.captain);
        reg.sync("captain.prime", move |_: Empty, _: &Call| c.prime())
    }

    /// After the runs domain reconciled: resume Captain if the last daemon left it running.
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            if self.safe_mode {
                return Ok(());
            }
            if let Err(e) = self.captain.recover().await {
                tracing::warn!(error = %e, "captain recovery failed");
            }
            self.captain.start_timers();
            let captain = Arc::clone(&self.captain);
            tokio::spawn(async move { captain.tell_untold().await });
            Ok(())
        })
    }

    /// Before the runs domain stops every process (domains stop in reverse order).
    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            self.captain.before_shutdown().await;
            self.captain.dispose();
        })
    }
}
