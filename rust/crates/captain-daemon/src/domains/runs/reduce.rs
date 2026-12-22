//! Agent events → run state (§6.1; TS `domains/runs/reduce.ts`).

use captain_adapters::{AgentEvent, BlockedKind};
use captain_core::RunState;

/// The run state an agent event implies, or `None` when it implies none. Illegal transitions are
/// `None` too: a late or duplicated hook must not move a run backwards.
#[must_use]
pub fn state_after(state: RunState, event: &AgentEvent) -> Option<RunState> {
    let target = target_of(event)?;
    (target != state && state.can_transition(target)).then_some(target)
}

fn target_of(event: &AgentEvent) -> Option<RunState> {
    match event {
        // Every launch carries a first message (the brief or the resume note), and its
        // UserPromptSubmit moves the run to working. Going idle here would let `wait idle` return
        // before the agent has read its brief.
        AgentEvent::SessionStarted { .. }
        // The process exit decides exited vs killed.
        | AgentEvent::SessionEnded { .. }
        | AgentEvent::LimitUsedUp { .. }
        | AgentEvent::Usage { .. } => None,
        AgentEvent::TurnStarted
        | AgentEvent::UserInput { .. }
        | AgentEvent::AssistantText { .. }
        | AgentEvent::ToolCall { .. } => Some(RunState::Working),
        AgentEvent::NeedsApproval { .. } => Some(RunState::WaitingPermission),
        // After Esc the agent waits at its prompt.
        AgentEvent::TurnEnded { .. } | AgentEvent::Interrupted => Some(RunState::Idle),
        AgentEvent::Error { .. } => Some(RunState::Errored),
        // A network prompt waits after the turn ended: the run is idle with an ask open. Any
        // other dialog stops everything until a person deals with it.
        AgentEvent::Blocked { kind, .. } => {
            (*kind != BlockedKind::Network).then_some(RunState::Stuck)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_signals_never_move_a_run_back() {
        let ended = AgentEvent::TurnEnded {
            last_message: None,
            background_work: false,
        };
        assert_eq!(state_after(RunState::Working, &ended), Some(RunState::Idle));
        assert_eq!(state_after(RunState::Idle, &ended), None);
        assert_eq!(
            state_after(RunState::Exited, &AgentEvent::TurnStarted),
            None
        );
        assert_eq!(
            state_after(
                RunState::Starting,
                &AgentEvent::SessionStarted {
                    session_ref: "s".into(),
                    source: captain_adapters::SessionSource::Startup,
                }
            ),
            None
        );
        let net = AgentEvent::Blocked {
            kind: BlockedKind::Network,
            detail: None,
        };
        assert_eq!(state_after(RunState::Idle, &net), None);
        let trust = AgentEvent::Blocked {
            kind: BlockedKind::WorkspaceTrust,
            detail: None,
        };
        assert_eq!(
            state_after(RunState::Starting, &trust),
            Some(RunState::Stuck)
        );
    }
}
