//! OSC 7501 program status (protocol 1.27): what the agent itself says it is doing. It goes on the
//! run as `agentStatus` so clients see it the moment it changes. Run state still comes from hooks;
//! the two are compared once the agent has kept a status for a while, and a disagreement is logged,
//! so we learn where either source is wrong before trusting this one with more.
//!
//! One thing only this signal sees: the agent blocked on the person with no hook saying so (a
//! sign-in that expired, a dialog no hook covers). After [`SETTLE`] with no open ask for the run,
//! the person is asked to answer in the terminal; the ask closes once the agent moves on.

use std::time::Duration;

use captain_adapters::pick;
use captain_core::{AgentStatus, AgentStatusKind, AskKind, Run, RunState, UpdateRunParams};
use captain_mux::status::{ProgramStatus, StatusKind, StatusState};
use captain_protocol::AskReason;

use super::early_exit::TOO_OLD;
use super::{ANSWER_IN_TERMINAL, Runs, lock};

/// How a blocked-without-hook ask begins: how it is found again to close.
const BLOCKED_IN_TERMINAL: &str = "The agent is waiting for you in its terminal";

/// The file Captain itself writes for a run: only a Claude that does not know it finds fault there.
const OWN_SETTINGS: &str = "/claude-settings.json ";
const ANSWER_ONCE: &str =
    "Claude keeps the answer for this repository: later agents do not ask again.";
/// After the name of a program that asks once for the whole computer (Gemini: signing in).
const ASKED_ONCE: &str = " keeps the answer: later agents do not ask again.";
const FIX_FILE: &str = "Every agent stops here until that file is fixed.";

/// Hooks and the agent's own report race by up to a turn's last hook; past this a difference is
/// real.
const SETTLE: Duration = Duration::from_secs(5);

impl Runs {
    pub fn on_program_status(&self, run_id: &str, report: &ProgramStatus) {
        // A sub-record speaks for a part of the program (a subagent), not for the run.
        if report.id.is_some() {
            return;
        }
        let (status, kind) = from_report(report);
        if status != AgentStatus::Working {
            lock(&self.st).rested.insert(run_id.to_owned());
        }
        let Ok(run) = self.get(run_id) else { return };
        if run.state.is_terminal()
            || (run.agent_status == Some(status) && run.agent_status_kind == kind)
        {
            return;
        }
        let p = UpdateRunParams {
            id: run.id.clone(),
            agent_status: Some((status, kind)),
            ..UpdateRunParams::default()
        };
        if let Err(e) = self.update(&p, "system") {
            tracing::warn!(run_id, error = %e, "agent status not recorded");
            return;
        }
        if status != AgentStatus::Blocked {
            self.close_blocked_asks(&run.id);
        }
        let Some(me) = self.me() else { return };
        let id = run.id;
        let msg = report.msg.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SETTLE).await;
            let Ok(now) = me.get(&id) else { return };
            if now.agent_status == Some(status)
                && now.agent_status_kind == kind
                && disagrees(status, now.state)
            {
                tracing::warn!(
                    run_id = %id,
                    agent = status.as_str(),
                    kind = kind.map(AgentStatusKind::as_str),
                    state = now.state.as_str(),
                    signal = now.last_signal.as_deref(),
                    "the agent's own status disagrees with the run state from hooks"
                );
            }
            if now.agent_status == Some(status) && now.agent_status_kind == kind {
                me.ask_if_unasked(&now, status, kind, msg.as_deref());
            }
        });
    }

    fn ask_if_unasked(
        &self,
        run: &Run,
        status: AgentStatus,
        kind: Option<AgentStatusKind>,
        msg: Option<&str>,
    ) {
        // Starting: the trust dialog has its own handling. Taken over: the person is at it.
        if status != AgentStatus::Blocked || run.state == RunState::Starting || run.taken_over {
            return;
        }
        let open = self
            .store
            .query(|c| c.ask_open_of_run(&run.id))
            .unwrap_or_default();
        if !open.is_empty() {
            return;
        }
        let (ask_kind, what) = match kind {
            Some(AgentStatusKind::Permission) => (AskKind::Permission, "to allow something"),
            Some(AgentStatusKind::Auth) => (AskKind::Stuck, "to sign in again"),
            Some(AgentStatusKind::Question) | None => (AskKind::Stuck, "to answer it"),
        };
        let said = msg.map_or_else(String::new, |m| format!(" It says: \"{m}\""));
        let body = format!("{BLOCKED_IN_TERMINAL}, {what}.{said} {ANSWER_IN_TERMINAL}");
        tracing::info!(run_id = %run.id, "agent blocked with no ask: asking the person");
        self.card(
            run,
            ask_kind,
            AskReason::BlockedInTerminal,
            body,
            Vec::new(),
        );
    }

    /// Claude asks about the repository before it starts. Such a run says nothing by itself: the
    /// person heard of it after two minutes, and not what it was about (exploratory I95, 12/23).
    pub(super) fn ask_start_dialog(&self, run: &Run, asked: &str) {
        let once = if asked.contains(OWN_SETTINGS) {
            TOO_OLD.to_owned()
        } else if asked.starts_with("Settings ") {
            FIX_FILE.to_owned()
        } else {
            match pick::called(&run.adapter) {
                "Claude" => ANSWER_ONCE.to_owned(),
                other => format!("{other}{ASKED_ONCE}"),
            }
        };
        let body = format!(
            "{BLOCKED_IN_TERMINAL}, to answer it. It says: \"{asked}\" {ANSWER_IN_TERMINAL} {once}"
        );
        self.card(
            run,
            AskKind::Stuck,
            AskReason::BlockedInTerminal,
            body,
            Vec::new(),
        );
    }

    pub(super) fn close_blocked_asks(&self, run_id: &str) {
        let open = self
            .store
            .query(|c| c.ask_open_of_run(run_id))
            .unwrap_or_default();
        for a in open {
            if a.is_card(AskReason::BlockedInTerminal, BLOCKED_IN_TERMINAL) {
                self.dismiss(&a.id, "The agent moved on.");
            }
        }
    }
}

fn from_report(r: &ProgramStatus) -> (AgentStatus, Option<AgentStatusKind>) {
    match r.state {
        // `clear` drops the program's record: nothing is going on, as far as it says.
        StatusState::Idle | StatusState::Clear => (AgentStatus::Idle, None),
        StatusState::Working => (AgentStatus::Working, None),
        StatusState::Done => (AgentStatus::Done, None),
        StatusState::Error => (AgentStatus::Error, None),
        StatusState::Blocked => (
            AgentStatus::Blocked,
            r.kind.map(|k| match k {
                StatusKind::Permission => AgentStatusKind::Permission,
                StatusKind::Question => AgentStatusKind::Question,
                StatusKind::Auth => AgentStatusKind::Auth,
            }),
        ),
    }
}

/// Whether a status the agent has kept for [`SETTLE`] contradicts the hook-driven state. Starting
/// agrees with anything: Claude's start-up dialogs (trust) come before any hook.
fn disagrees(agent: AgentStatus, state: RunState) -> bool {
    use RunState::{Idle, WaitingPermission, Working};
    match agent {
        AgentStatus::Working => matches!(state, Idle | WaitingPermission),
        AgentStatus::Blocked => matches!(state, Working | Idle),
        AgentStatus::Idle | AgentStatus::Done => matches!(state, Working | WaitingPermission),
        AgentStatus::Error => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: StatusState, kind: Option<StatusKind>, id: Option<&str>) -> ProgramStatus {
        ProgramStatus {
            state,
            kind,
            id: id.map(str::to_owned),
            app: Some("claude-code".into()),
            progress: None,
            title: None,
            msg: None,
        }
    }

    #[test]
    fn reports_map_to_run_fields() {
        let r = report(StatusState::Blocked, Some(StatusKind::Question), None);
        assert_eq!(
            from_report(&r),
            (AgentStatus::Blocked, Some(AgentStatusKind::Question))
        );
        let r = report(StatusState::Clear, None, None);
        assert_eq!(from_report(&r), (AgentStatus::Idle, None));
    }

    #[test]
    fn only_real_contradictions_count() {
        assert!(disagrees(AgentStatus::Blocked, RunState::Working));
        assert!(disagrees(AgentStatus::Working, RunState::Idle));
        assert!(disagrees(AgentStatus::Idle, RunState::Working));
        assert!(!disagrees(
            AgentStatus::Blocked,
            RunState::WaitingPermission
        ));
        assert!(!disagrees(AgentStatus::Blocked, RunState::Starting));
        assert!(!disagrees(AgentStatus::Working, RunState::Working));
        assert!(!disagrees(AgentStatus::Done, RunState::Idle));
    }
}
