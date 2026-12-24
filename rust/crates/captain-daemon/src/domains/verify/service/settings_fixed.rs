//! Checks that could not run because `config.json` could not be used run once it can again. Each
//! left a card that waited for the person, who had to start every one of them after correcting one
//! file; an editor that empties the file for a moment while it saves left such cards too (LD76,
//! 12/24).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use captain_core::{AskListParams, AskState};

use super::Verify;
use crate::domains::workspace_config::{self, UNUSABLE};

const EVERY: Duration = Duration::from_secs(3);

impl Verify {
    /// Looks at the file until the daemon stops, and at the cards only when it changed.
    pub(super) fn watch_settings(self: Arc<Self>) {
        tokio::spawn(async move {
            let mut seen = None;
            loop {
                let now = self.settings_changed_at();
                if seen != Some(now) {
                    seen = Some(now);
                    self.check_with_settings().await;
                }
                tokio::select! {
                    () = self.rt.shutdown.cancelled() => return,
                    () = tokio::time::sleep(EVERY) => {}
                }
            }
        });
    }

    /// `None`: there is no file, which is fine too.
    fn settings_changed_at(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.rt.config.home.join("config.json")).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    pub(super) async fn check_with_settings(self: &Arc<Self>) {
        if workspace_config::load(&self.rt.config.home)
            .usable("verify")
            .is_err()
        {
            return;
        }
        let p = AskListParams {
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        let open = match self.store.query(|c| c.ask_all(&p)) {
            Ok(open) => open,
            Err(e) => {
                tracing::warn!(error = %e, "could not look for checks that waited for the settings");
                return;
            }
        };
        for a in open {
            let Some(task) = a.task_id.as_deref().filter(|_| waited_for_settings(&a)) else {
                continue;
            };
            // Another failure is a card of its own.
            if let Err(e) = self.verify_or_tell(task, "settings").await {
                tracing::warn!(task, error = %e, "the check still cannot run");
            }
        }
    }
}

fn waited_for_settings(a: &captain_core::Ask) -> bool {
    super::not_checked::is_ours(a) && a.body.contains(UNUSABLE)
}
