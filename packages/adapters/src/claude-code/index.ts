import type { Adapter, RunContext, SendAction } from '../types.ts';
import { plan, userLine } from './launch.ts';
import { isAtInputPrompt } from './screen.ts';
import { translate } from './translate.ts';

/** Strip ESC and other C0/C1 controls: an embedded `ESC[201~` would end a bracketed paste early. */
export function stripControls(text: string): string {
  // eslint-disable-next-line no-control-regex -- matching control characters is the point
  return text.replaceAll(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, '');
}

function inboxPath(ctx: RunContext): string {
  if (ctx.plan.inboxPath === undefined) throw new Error(`run ${ctx.run.id} has no inbox socket`);
  return ctx.plan.inboxPath;
}

export const claudeCodeAdapter: Adapter = {
  id: 'claude-code',
  capabilities: {
    resume: true,
    signals: 'hooks',
    toolAllowList: true,
    approvals: 'decide',
    headless: true,
  },
  plan,
  approvalReply(decision): string {
    // PermissionRequest decision control (code.claude.com/docs/en/hooks).
    return JSON.stringify({
      hookSpecificOutput: {
        hookEventName: 'PermissionRequest',
        decision: decision.allow
          ? { behavior: 'allow' }
          : {
              behavior: 'deny',
              message: decision.message ?? 'Denied by the user in Captain.',
            },
      },
    });
  },
  send(ctx, text, msgId): SendAction {
    if (ctx.plan.kind === 'headless') return { via: 'stdin', line: userLine(text) };
    // The inbox delivers between tool calls while working and starts a turn when idle (spike §2).
    return {
      via: 'socket',
      path: inboxPath(ctx),
      frame: {
        type: 'user',
        session_id: ctx.plan.sessionRef,
        message: { role: 'user', content: text },
        msg_id: msgId,
        priority: 'next',
      },
    };
  },
  interrupt(ctx): SendAction | null {
    if (ctx.plan.kind === 'headless') {
      return {
        via: 'stdin',
        line: {
          type: 'control_request',
          request_id: `int-${ctx.run.id}`,
          request: { subtype: 'interrupt' },
        },
      };
    }
    // Esc in the TUI interrupts, but only while working, i.e. never at an empty prompt; pty sends
    // require one. Interactive interrupts stay with the person who has taken over.
    return null;
  },
  exit(ctx): readonly SendAction[] {
    // Headless: the Supervisor closes stdin (exit code 1 then counts as a normal end, spike §3).
    if (ctx.plan.kind === 'headless') return [];
    return [{ via: 'pty', bytes: '/exit\r', requireInputPrompt: true }];
  },
  translate,
  isAtInputPrompt,
};
