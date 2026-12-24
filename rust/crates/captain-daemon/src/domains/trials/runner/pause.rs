//! A variant whose agent was stopped by something that passes: the usage limit, or Claude's servers.
//! An ordinary task's agent goes on by itself (`runs/service/limit.rs`, `outage.rs`). A variant was
//! over: what it had spent was lost, and the person had to pay for the whole eval again (exploratory
//! HS112, 12/24). The runs domain has these agents go on too; the eval waits for them here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use captain_adapters::{AgentEvent, ErrorKind};
use captain_core::{Run, RunState};

use crate::domains::trials::{Live, Phase, Trials};

const LOOK: Duration = Duration::from_millis(500);
/// Errored and on nobody's list: the agents are told one after the other that the limit is over.
const GIVEN_UP: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Default)]
pub(crate) struct Pause {
    /// The last error is one that passes.
    passes: bool,
    since: Option<Instant>,
    /// What the worker stood still for: no part of the time it needed.
    pub lost: Duration,
}

impl Pause {
    /// Takes in what the agent did. `works`: it is the variant's worker, not its verifier.
    pub(crate) fn heard(&mut self, event: &AgentEvent, works: bool) {
        match event {
            AgentEvent::Error {
                kind, retryable, ..
            } => self.passes = *retryable || *kind == ErrorKind::RateLimit,
            AgentEvent::UserInput { .. } | AgentEvent::ToolCall { .. } => {
                self.passes = false;
                if let Some(since) = self.since.take().filter(|_| works) {
                    self.lost += since.elapsed();
                }
            }
            _ => {}
        }
    }
}

/// The run that `live` waits for.
fn awaited(live: &Live) -> Option<&str> {
    match &live.phase {
        Phase::Working { run } => Some(run),
        Phase::Judging { verifier, .. } => Some(verifier),
        Phase::Collecting { .. } => None,
    }
}

impl Trials {
    /// Whether the agent, stopped by an error, is one that will be told to go on.
    pub(super) fn is_paused(self: &Arc<Self>, run: &Run) -> bool {
        if run.state != RunState::Errored {
            return false;
        }
        let listed = self.rt.run_control().goes_on_later(&run.id);
        let begun = self.paused(&run.id, |p| {
            let waits = p.passes || listed;
            let news = waits && p.since.is_none();
            if news {
                p.since = Some(Instant::now());
            }
            (waits, news)
        });
        let Some((waits, news)) = begun else {
            return false;
        };
        if news {
            tracing::info!(run_id = run.id, "a trial's agent waits to go on");
            tokio::spawn(Arc::clone(self).wait_out(run.id.clone()));
        }
        waits
    }

    fn paused<T>(&self, run_id: &str, f: impl FnOnce(&mut Pause) -> T) -> Option<T> {
        let mut st = self.lock();
        let key = st.by_run.get(run_id).cloned()?;
        let live = st.variants.get_mut(&key)?;
        (awaited(live) == Some(run_id)).then(|| f(&mut live.pause))
    }

    async fn wait_out(self: Arc<Self>, run_id: String) {
        let mut listed_at = Instant::now();
        loop {
            tokio::time::sleep(LOOK).await;
            if self.rt.shutdown.is_cancelled() {
                return;
            }
            let Ok(got) = self.store.query(|c| c.run_get(&run_id)) else {
                return;
            };
            // It goes on, or it has ended: that is heard by itself.
            if got.run.state != RunState::Errored {
                return;
            }
            if self.rt.run_control().goes_on_later(&run_id) {
                listed_at = Instant::now();
            }
            if listed_at.elapsed() < GIVEN_UP {
                continue;
            }
            let ours = self.paused(&run_id, |p| {
                p.since = None;
                p.passes = false;
            });
            if ours.is_some() {
                tracing::warn!(run_id, "nobody has a trial's agent go on any more");
                self.on_run_changed(&got.run);
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_error_that_passes_is_waited_out() {
        let mut p = Pause::default();
        for (kind, retryable, waits) in [
            (ErrorKind::RateLimit, false, true),
            (ErrorKind::Api, true, true),
            (ErrorKind::Api, false, false),
            (ErrorKind::Auth, false, false),
        ] {
            let error = AgentEvent::Error {
                kind,
                message: "x".into(),
                retryable,
            };
            p.heard(&error, true);
            assert_eq!(p.passes, waits, "{kind:?}");
        }
    }
}
