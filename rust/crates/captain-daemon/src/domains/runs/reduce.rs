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

/// Whether `event` is a command that ended after the turn it belongs to. Codex answers a message
/// while a command runs, and ends its turn: the command's end came later, and the run was "working"
/// for good (exploratory test 12/25). Its next turn begins with a message.
#[must_use]
pub fn is_late(state: RunState, event: &AgentEvent) -> bool {
    state == RunState::Idle && matches!(event, AgentEvent::ToolCall { .. })
}

/// What an event says of a run whose start is not recorded yet. `idle_at_start`: launched without a
/// first message, so its session starts at the prompt.
#[must_use]
pub fn state_at_start(event: &AgentEvent, idle_at_start: bool) -> Option<RunState> {
    match event {
        AgentEvent::SessionStarted { .. } => idle_at_start.then_some(RunState::Idle),
        _ => state_after(RunState::Starting, event),
    }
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
    fn a_session_that_starts_without_a_message_is_idle() {
        let started = AgentEvent::SessionStarted {
            session_ref: "s".into(),
            source: captain_adapters::SessionSource::Resume,
        };
        assert_eq!(state_at_start(&started, true), Some(RunState::Idle));
        assert_eq!(state_at_start(&started, false), None, "its brief follows");
        let turn = state_at_start(&AgentEvent::TurnStarted, false);
        assert_eq!(turn, Some(RunState::Working));
    }

    #[test]
    fn a_command_that_ends_after_its_turn_is_late() {
        let tool = AgentEvent::ToolCall {
            name: "Bash".into(),
            summary: "Bash: npm test".into(),
            ok: None,
            refs: None,
            opened_pr: None,
            answers: None,
        };
        assert!(is_late(RunState::Idle, &tool));
        assert!(!is_late(RunState::Working, &tool));
        assert!(!is_late(RunState::Errored, &tool), "it goes on after all");
        assert!(!is_late(RunState::Idle, &AgentEvent::TurnStarted));
    }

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
