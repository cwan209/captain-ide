//! The runs as the rest of the daemon sees them: start, stop and speak to one, know its token, watch
//! its terminal.

use captain_adapters::Origin;
use captain_core::{Run, RunRole};
use captain_protocol::{CaptainError, Role};

use super::RunsDomain;
use crate::caller::{CallerRun, RunTokens};
use crate::domain::BoxFuture;
use crate::run_control::{RunControl, SendOutcome, StartRunRequest, StopOptions};
use crate::runtime::RunRegistry;
use crate::terminal::{Attached, TerminalHost, TerminalSink};

impl RunControl for RunsDomain {
    fn start_run<'a>(
        &'a self,
        req: StartRunRequest,
        actor: &'a str,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(self.runs.start_run(req, actor))
    }

    fn stop_run<'a>(
        &'a self,
        run_id: &'a str,
        opts: StopOptions,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(self.runs.stop_run(run_id, opts))
    }

    fn send_to_run<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
        origin: Origin,
    ) -> BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        Box::pin(self.runs.send_with_tools(run_id, text, origin))
    }

    fn write_to_agent<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
        words: &'a str,
        origin: Origin,
    ) -> BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        Box::pin(self.write(run_id, text, words, origin))
    }

    fn take_up_again<'a>(
        &'a self,
        prev: &'a str,
        req: StartRunRequest,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(self.runs.take_up_again(prev, req))
    }

    fn briefed_again_at(&self, task_id: &str) -> Option<String> {
        self.runs.briefed_again_at(task_id)
    }

    fn resume_variant<'a>(
        &'a self,
        run_id: &'a str,
        policy: captain_adapters::RunPolicy,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(self.runs.resume_variant(run_id, policy))
    }

    fn goes_on_later(&self, run_id: &str) -> bool {
        self.runs.waits_for_limit(run_id) || self.runs.in_outage(run_id)
    }

    fn is_stopping(&self, run_id: &str) -> bool {
        self.runs.is_stopping(run_id)
    }

    fn stopped_by_person(&self, run_id: &str) -> bool {
        self.runs.stopped_by_person(run_id)
    }

    fn keep_for_go_on(&self, run_id: &str, text: &str) -> bool {
        self.runs.keep_for_go_on(run_id, text, Origin::User)
    }

    fn is_follow_up(&self, run_id: &str) -> bool {
        self.runs.is_follow_up(run_id)
    }

    fn has_background_work(&self, run_id: &str) -> bool {
        self.runs.had_background_work(run_id)
    }

    fn is_preparing(&self, task_id: &str) -> bool {
        self.runs.is_preparing(task_id)
    }

    fn release_starts(&self) {
        self.runs.release_starts();
    }

    fn start_waits(&self, task_id: Option<&str>) -> bool {
        self.runs.start_waits(task_id)
    }

    fn starts_one(&self) -> bool {
        self.runs.starts_one()
    }

    fn next_start(&self) -> Option<std::time::Instant> {
        self.runs.next_start()
    }

    fn is_awaiting_approval(&self, ask_id: &str) -> bool {
        self.runs.is_awaiting_approval(ask_id)
    }

    fn go_on_with_answer<'a>(
        &'a self,
        run_id: &'a str,
        words: &'a str,
        origin: Origin,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Err(e) = self.write(run_id, words, words, origin).await {
                self.runs.still_not_started(run_id, &e);
            }
        })
    }

    fn start_again_after_trust<'a>(&'a self, run_id: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(self.runs.start_again_after_trust(run_id))
    }

    fn model_chosen<'a>(
        &'a self,
        run_id: &'a str,
        model: &'a str,
        actor: &'a str,
    ) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(self.runs.start_on_model(run_id, model, actor))
    }

    fn network_decided<'a>(&'a self, ask: &'a captain_core::Ask) -> BoxFuture<'a, ()> {
        Box::pin(self.runs.on_network_decided(ask))
    }

    fn post_agreed<'a>(&'a self, ask: &'a captain_core::Ask, again: bool) -> BoxFuture<'a, ()> {
        Box::pin(self.runs.post_agreed(ask, again))
    }

    fn sandbox_prompt<'a>(&'a self, run_id: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(self.runs.sandbox_prompt_after_turn(run_id))
    }

    fn interrupt_run<'a>(&'a self, run_id: &'a str) -> BoxFuture<'a, Result<bool, CaptainError>> {
        Box::pin(self.runs.interrupt_run(run_id))
    }

    fn relay_to_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async move {
            match self.captain.get() {
                Some(c) => c.relay(text).await,
                None => Ok(()),
            }
        })
    }

    fn notify_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async move {
            if let Some(c) = self.captain.get() {
                c.notify(Origin::System, text).await;
            }
            Ok(())
        })
    }

    fn mention_to_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async move {
            if let Some(c) = self.captain.get() {
                c.mention(text);
            }
            Ok(())
        })
    }

    fn style_note_captain(&self, run_id: &str, text: &str) {
        if let Some(c) = self.captain.get() {
            c.style_note(run_id, text);
        }
    }
}

impl RunTokens for RunsDomain {
    fn verify(&self, run_id: &str, token: &str) -> Option<CallerRun> {
        let rec = self.runs.verify_token(run_id, token)?;
        let role = match rec.run.role {
            RunRole::Captain => Role::Captain,
            RunRole::Leader => Role::Leader,
            RunRole::Worker => Role::Worker,
            RunRole::Verifier => Role::Verifier,
        };
        Some(CallerRun {
            id: rec.run.id,
            role,
            task_id: rec.run.task_id,
            trial_id: rec.run.trial_id,
        })
    }

    fn may_act(&self, run_id: &str) -> bool {
        self.store
            .query(|c| c.run_get(run_id))
            .is_ok_and(|r| !r.run.state.is_terminal())
    }
}

impl RunRegistry for RunsDomain {
    fn live_count(&self) -> usize {
        self.runs.live_count()
    }
}

impl TerminalHost for RunsDomain {
    fn attach(
        &self,
        run_id: &str,
        cols: u16,
        rows: u16,
        sink: Box<dyn TerminalSink>,
    ) -> Option<Attached> {
        self.runs.supervisor().attach(run_id, cols, rows, sink)
    }
}
