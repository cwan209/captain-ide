import { canTransition, type AgentEvent, type RunState } from '@captain/protocol';

/**
 * The run state an agent event implies (§6.1), or null when it implies none. Illegal transitions
 * return null too: a late or duplicated hook must not move a run backwards.
 */
export function stateAfter(state: RunState, event: AgentEvent): RunState | null {
  const target = targetOf(state, event);
  if (target === null || target === state) return null;
  return canTransition(state, target) ? target : null;
}

function targetOf(state: RunState, event: AgentEvent): RunState | null {
  switch (event.t) {
    case 'session_started':
      // An interactive run with a brief submits it right away and goes to working next.
      return state === 'starting' ? 'idle' : null;
    case 'turn_started':
    case 'user_input':
    case 'assistant_text':
    case 'tool_call':
      return 'working';
    case 'needs_approval':
      return 'waiting_permission';
    case 'turn_ended':
      return 'idle';
    case 'error':
      return 'errored';
    // After Esc the agent waits at its prompt.
    case 'interrupted':
      return 'idle';
    // Nothing will happen until a person deals with the dialog; the reaper would say the same later.
    case 'blocked':
      return 'stuck';
    // The process exit decides exited vs killed.
    case 'session_ended':
    case 'usage':
      return null;
  }
}
