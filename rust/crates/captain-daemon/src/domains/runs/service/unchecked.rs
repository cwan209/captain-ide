//! Agents whose calls nothing can check. Auto mode's safety check runs on Anthropic's server, and a
//! company gateway may not pass it on: Claude Code then refuses almost every command and tells only
//! the agent. The person saw workers that "ended their turn twice", one after the other, and not
//! what to change (exploratory I88, 12/23).

use captain_core::{AskKind, AskListParams, AskState, CreateAskParams};
use captain_protocol::CaptainError;

use super::{Runs, lock};

/// How the card starts: how the daemon finds it again, and what the desktop app reads.
const LEAD: &str = "Claude Code refuses what agents want to run";

impl Runs {
    /// At the end of a turn: one card for all agents, while none is open.
    pub(super) async fn tell_if_unchecked(&self, run_id: &str) {
        let Ok(run) = self.store.query(|c| c.run_get(run_id)).map(|r| r.run) else {
            return;
        };
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return;
        };
        // Only what is new, also in a session that was resumed: a card the person closed does not
        // come back for an old refusal.
        let from = lock(&self.checked_logs).get(run_id).copied();
        let (log, size) = self.log_tail(&run, from).await;
        lock(&self.checked_logs).insert(run_id.to_owned(), size);
        if adapter.session_unchecked(&log, &run.created_at)
            && let Err(e) = self.unchecked_card()
        {
            tracing::warn!(run_id, error = %e, "could not tell the person that no command is checked");
        }
    }

    fn unchecked_card(&self) -> Result<(), CaptainError> {
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })?;
        if open
            .iter()
            .any(|a| a.author == "system" && a.body.starts_with(LEAD))
        {
            return Ok(());
        }
        let p = CreateAskParams {
            body: format!(
                "{LEAD}: the safety check of its auto mode does not reach them, so agents cannot work. Usually Claude's requests go through a company gateway (ANTHROPIC_BASE_URL) that does not pass the check on.\nTo go on now: set \"agents\": {{\"permissionMode\": \"acceptEdits\"}} in \"{}\", then stop the agents and start their tasks again. Nothing checks their commands then: a worker asks you about what no rule allows.\nTo keep auto mode: ask whoever runs the gateway to pass the check on, see https://code.claude.com/docs/en/auto-mode-classifier-billing",
                self.opts.home.join("config.json").display()
            ),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }
}
