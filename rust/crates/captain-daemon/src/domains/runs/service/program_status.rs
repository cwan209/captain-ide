//! OSC 7501 program status (protocol 1.27): what the agent itself says it is doing. It goes on the
//! run as `agentStatus` so clients see it the moment it changes. Run state still comes from hooks;
//! the two are compared once the agent has kept a status for a while, and a disagreement is logged,
//! so we learn where either source is wrong before trusting this one with more.

use std::time::Duration;

use captain_core::{AgentStatus, AgentStatusKind, RunState, UpdateRunParams};
use captain_mux::status::{ProgramStatus, StatusKind, StatusState};

use super::Runs;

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
        let Some(me) = self.me() else { return };
        let id = run.id;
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
        });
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
