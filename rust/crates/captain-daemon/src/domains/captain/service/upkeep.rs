//! What runs on a clock: checkpoints, session rotation, idle nudges and expiring asks.

use std::sync::Arc;

use captain_core::domains::asks::DismissParams;
use captain_core::{
    AskKind, AskListParams, AskState, CaptainHistoryParams, CaptainMessageKind, CheckpointParams,
    Origin, RunState,
};
use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::Captain;
use crate::clock::ms_from_iso;
use crate::domains::captain::chat::Pending;
use crate::domains::captain::checkpoint::{build_digest, write_checkpoint_files};
use crate::run_control::short_id;

pub(super) fn hours(ms: i64) -> String {
    if ms >= 3_600_000 {
        format!("{} h", (ms + 1_800_000) / 3_600_000)
    } else {
        format!("{} s", (ms + 500) / 1000)
    }
}

/// How much more of its context a session must have used than it began with.
const WORTH_A_FRESH_START_PCT: f64 = 15.0;

impl Captain {
    /// `capi captain checkpoint` (§11): store Captain's note with the daemon's digest, write the
    /// files, and (rotate, the default) replace the session once its current turn is over. Only a
    /// headless Captain rotates: a terminal belongs to the person.
    pub async fn checkpoint(
        &self,
        caller_run: Option<&str>,
        note: &str,
        rotate: Option<bool>,
    ) -> Result<Value, CaptainError> {
        let live = self.live();
        let now = self.now();
        let rotate = rotate.unwrap_or(true) && live.is_some() && self.daemon_driven();
        let digest = self.store.query(|c| build_digest(c, note, &now))?;
        let p = CheckpointParams {
            run_id: live.as_ref().map(|r| r.id.clone()),
            note: note.to_owned(),
            digest,
            rotate,
        };
        let actor = if caller_run.is_none() {
            "user"
        } else {
            "captain"
        };
        let checkpoint = self
            .store
            .command_as(actor, |c, ctx| c.captain_checkpoint(ctx, &p))?
            .checkpoint;
        let files = self
            .store
            .query(|c| {
                write_checkpoint_files(c, &self.opts.home, &self.opts.workspace, &checkpoint)
            })
            .unwrap_or_else(|e| {
                // The checkpoint is in the database either way; files are a convenience copy.
                tracing::warn!(error = %e, "checkpoint files not written");
                Vec::new()
            });
        if let Some(l) = &live {
            self.note(
                &l.id,
                &format!("Checkpoint {} written", short_id(&checkpoint.id)),
            );
        }
        let result = |rotation: &str| json!({ "checkpoint": checkpoint, "files": files, "rotation": rotation });
        let Some(live) = live.filter(|_| rotate) else {
            return Ok(result("none"));
        };
        // Captain calling this is mid-turn (it is a tool call): wait for the turn to end. The
        // person calling it while Captain is idle: rotate now.
        if caller_run.is_none() && live.state == RunState::Idle {
            self.rotate(Some(live.id.clone())).await;
            return Ok(result("done"));
        }
        self.lock().rotate_after = Some(live.id);
        Ok(result("pending"))
    }

    /// End the session that checkpointed and start a fresh one from the checkpoint.
    pub(super) async fn rotate(&self, expected: Option<String>) {
        let _g = self.serial.lock().await;
        let target = {
            let mut st = self.lock();
            let t = expected.or_else(|| st.rotate_after.clone());
            st.rotate_after = None;
            t
        };
        let Some(live) = self.live() else { return };
        if target.as_deref() != Some(live.id.as_str()) || !self.daemon_driven() {
            return;
        }
        self.lock().afresh = Some((None, None));
        self.stop_for_switch(Some(&live)).await;
        // Through deliver, so the first input is a dock row: it is what makes the new session one
        // that can be resumed later (resumableRun).
        match self
            .deliver(Pending {
                origin: Origin::System,
                // The desktop chat knows this by its first words (`HOUSEKEEPING` in its `quiet.rs`).
                text: "Continue from the checkpoint above. Nothing new has arrived yet: unless another message came with this, answer with only \"ok\".".to_owned(),
            })
            .await
        {
            Ok((_, run_id, _)) => {
                self.lock().afresh = Some((Some(run_id.clone()), None));
                let was = short_id(&live.id);
                self.note(
                    &run_id,
                    &format!("Fresh session from the checkpoint (was {was})"),
                );
            }
            Err(e) => {
                self.lock().afresh = None;
                tracing::error!(error = %e, "captain rotation failed");
            }
        }
    }

    /// Remind Captain to checkpoint after a while or when its context fills up, and close
    /// questions nobody answered (§11).
    pub fn start_timers(self: &Arc<Self>) {
        self.start_done_news();
        let me = Arc::downgrade(self);
        let tick = self.opts.tick;
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        let h = tokio::spawn(async move {
            let mut t = tokio::time::interval(tick);
            t.tick().await;
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = t.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
                let Some(me) = me.upgrade() else { break };
                me.nudge_check().await;
                if let Err(e) = me.expire_asks() {
                    tracing::warn!(error = %e, "expiring Quoll asks failed");
                }
            }
        });
        self.keep(h);
    }

    async fn nudge_check(&self) {
        let Some(live) = self.live() else { return };
        if !self.daemon_driven() || self.lock().rotate_after.is_some() {
            return;
        }
        let Ok(last) = self
            .store
            .query(captain_core::Core::captain_latest_checkpoint)
        else {
            return;
        };
        let key = format!(
            "{}|{}",
            live.id,
            last.as_ref().map_or("", |c| c.id.as_str())
        );
        if self.lock().nudged.as_deref() == Some(key.as_str()) {
            return;
        }
        let started = live.started_at.as_deref().unwrap_or(&live.created_at);
        let started_ms = ms_from_iso(started).unwrap_or(0);
        let last_ms = last
            .as_ref()
            .and_then(|c| ms_from_iso(&c.created_at))
            .unwrap_or(started_ms);
        let since = last_ms.max(started_ms);
        let age = self.rt.clock.now_ms() - since;
        let grown = live.ctx_pct.filter(|p| self.grown(&live.id, *p));
        let full = grown.is_some_and(|p| p >= self.opts.checkpoint_at_ctx_pct);
        let cooling = grown.is_some_and(|p| self.cooling(&live, p));
        if age < self.opts.checkpoint_every_ms && !full && !cooling {
            return;
        }
        // Idle since the last checkpoint (nothing from the person or an agent): a checkpoint would
        // only restate the old one, and the fresh session would re-ask its open questions (Mac
        // mini: 11 rotations in 36 idle hours, ~$10).
        let since_cp = last
            .as_ref()
            .and_then(|c| ms_from_iso(&c.created_at))
            .unwrap_or(0);
        if !full && !self.active_since(since_cp) {
            return;
        }
        self.lock().nudged = Some(key);
        let why = if full {
            format!(
                "your context is {}% full",
                live.ctx_pct.unwrap_or(0.0).round()
            )
        } else if cooling {
            "nobody wrote for a while".to_owned()
        } else {
            "it has been a while".to_owned()
        };
        self.notify(
            Origin::System,
            // The desktop chat knows this by its first words (`HOUSEKEEPING` in its `quiet.rs`).
            &format!(
                "Checkpoint time ({why}). Run `capi captain checkpoint --note \"<what the next session must know that the task tree and asks don't say>\"`. After this turn a fresh session continues from it. Answer whatever else came with this; otherwise answer with only \"ok\"."
            ),
        )
        .await;
    }

    /// False while a session that began from a checkpoint holds little more than it began with:
    /// another one would begin as full. With much set up and a small window, Captain started
    /// afresh once a minute with nobody there (exploratory I106, 12/24).
    fn grown(&self, run_id: &str, pct: f64) -> bool {
        let mut st = self.lock();
        match st.afresh.as_mut() {
            Some((None, _)) => false,
            Some((Some(id), began)) if id == run_id => {
                pct >= *began.get_or_insert(pct) + WORTH_A_FRESH_START_PCT
            }
            _ => true,
        }
    }

    /// Something the person or an agent sent Captain after `since` (ms).
    fn active_since(&self, since: i64) -> bool {
        let page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(200),
        });
        page.is_ok_and(|p| {
            p.items.iter().any(|m| {
                m.kind == CaptainMessageKind::UserText
                    && matches!(m.origin, Origin::User | Origin::Agent)
                    && ms_from_iso(&m.created_at).is_some_and(|t| t > since)
            })
        })
    }

    /// Questions Captain asked the person that nobody answered within the TTL close as dismissed:
    /// left open, each fresh session asked them again.
    fn expire_asks(&self) -> Result<(), CaptainError> {
        let ttl = self.opts.ask_ttl_ms;
        let now = self.rt.clock.now_ms();
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".to_owned()),
                ..AskListParams::default()
            })
        })?;
        for a in open {
            if a.author != "captain" || a.kind != AskKind::Question {
                continue;
            }
            if now - ms_from_iso(&a.created_at).unwrap_or(now) < ttl {
                continue;
            }
            let p = DismissParams {
                id: a.id.clone(),
                reason: Some(format!("expired: no answer in {}", hours(ttl))),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }
}
