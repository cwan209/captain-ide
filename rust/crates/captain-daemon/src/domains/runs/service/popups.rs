//! Pop-ups an agent opens on its own while it works, with nothing for anyone to decide (Claude
//! Code's LSP plugin suggestion, #684). Left open they hold the prompt, so messages wait, and a
//! stray Enter from someone watching would install a plugin. The adapter names the keys that
//! close one; they are typed only while it is still on screen.

use std::time::Duration;

use captain_adapters::ScreenProbe;

use super::{Runs, lock};

/// A pop-up is drawn once and waits; looking again at most this often costs one screen read.
const POPUP_CHECK_DELAY: Duration = Duration::from_millis(1000);

/// The `probing` key of a run's pending pop-up check (start probes use the bare run id).
fn key(run_id: &str) -> String {
    format!("popup:{run_id}")
}

impl Runs {
    /// The run's screen changed after start: look for a pop-up a little later, once.
    pub(super) fn watch_popups(&self, run_id: &str) {
        if !lock(&self.st).probing.insert(key(run_id)) {
            return;
        }
        let Some(me) = self.me() else {
            lock(&self.st).probing.remove(&key(run_id));
            return;
        };
        let id = run_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(POPUP_CHECK_DELAY).await;
            lock(&me.st).probing.remove(&key(&id));
            me.dismiss_popup(&id).await;
        });
    }

    async fn dismiss_popup(&self, run_id: &str) {
        let Ok(run) = self.get(run_id) else { return };
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return;
        };
        let Some(probe) = self.sup.probe(run_id) else {
            return;
        };
        let Some(keys) = adapter.dismiss_popup(&probe) else {
            return;
        };
        let action = captain_adapters::SendAction::Pty {
            bytes: keys.to_owned(),
            require_input_prompt: false,
        };
        // Checked again right before typing: Esc on a screen without the pop-up would interrupt
        // the agent's turn.
        let still_open = |s: &ScreenProbe| adapter.dismiss_popup(s).is_some();
        let r = self.sup.deliver(run_id, &action, &still_open).await;
        tracing::info!(run_id, result = ?r, "closed an agent pop-up");
    }
}
