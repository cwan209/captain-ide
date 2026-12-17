import type { AgentEventEnvelope, Run, RunId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import {
  checkReplyStyle,
  REMINDER_MARK,
  reminderText,
  type ReplyStyleSettings,
  type ReplyStyleViolation,
} from './replyStyle.ts';

/** What the policy needs to know about a run. */
export type CheckedRun = Pick<Run, 'id' | 'role' | 'taskId'>;

export interface ReplyStylePolicyDeps {
  bus: Bus;
  log: Logger;
  /** Read at each turn, so a changed config.json applies without a restart. */
  settings: () => ReplyStyleSettings;
  /** The run an event belongs to, or null when it is unknown. */
  runOf: (id: RunId) => CheckedRun | null;
  /** Send the reminder the way the daemon talks to that run (Captain: its dock, as `system`). */
  remind: (run: CheckedRun, text: string) => Promise<void>;
  /** Make the finding visible beside the run's work (e.g. a task note); Captain's dock row is enough. */
  record?: (run: CheckedRun, violations: readonly ReplyStyleViolation[], reminded: boolean) => void;
  nowMs: () => number;
}

interface RunState {
  lastRemindedMs: number | null;
  /** The running turn answers a reminder: its reply is not checked, so reminders never loop. */
  answeringReminder: boolean;
}

/**
 * Reply style check (§12) as a Stop handler: reads only neutral AgentEvents, reminds and never
 * blocks, never asks the person.
 */
export class ReplyStylePolicy {
  private readonly state = new Map<RunId, RunState>();
  private off: (() => void) | null = null;

  private readonly d: ReplyStylePolicyDeps;

  constructor(deps: ReplyStylePolicyDeps) {
    this.d = deps;
  }

  start(): void {
    this.off ??= this.d.bus.on('run.agent_event', (env) => {
      try {
        this.onEvent(env);
      } catch (err) {
        this.d.log.warn('reply style check failed', errorFields(err));
      }
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
    this.state.clear();
  }

  /** Exposed for tests; the bus calls it. */
  onEvent(env: AgentEventEnvelope): void {
    const ev = env.event;
    if (ev.t === 'session_ended') {
      this.state.delete(env.runId);
      return;
    }
    if (ev.t === 'user_input') {
      if (ev.text.includes(REMINDER_MARK)) this.of(env.runId).answeringReminder = true;
      return;
    }
    if (ev.t !== 'turn_ended') return;
    const st = this.state.get(env.runId);
    if (st?.answeringReminder === true) {
      st.answeringReminder = false;
      return;
    }
    const reply = ev.lastMessage ?? '';
    if (reply.trim() === '') return;
    const settings = this.d.settings();
    if (!settings.enabled) return;
    const run = this.d.runOf(env.runId);
    if (run === null || !settings.roles.includes(run.role)) return;
    const violations = checkReplyStyle(reply, settings);
    if (violations.length === 0) return;
    const s = this.of(run.id);
    const now = this.d.nowMs();
    const remind = s.lastRemindedMs === null || now - s.lastRemindedMs >= settings.cooldownMs;
    this.d.log.info('reply style not followed', {
      runId: run.id,
      role: run.role,
      rules: violations.map((v) => v.rule),
      reminded: remind,
    });
    this.d.record?.(run, violations, remind);
    if (!remind) return;
    s.lastRemindedMs = now;
    void this.d.remind(run, reminderText(violations)).catch((err: unknown) => {
      this.d.log.warn('reply style reminder not delivered', { runId: run.id, ...errorFields(err) });
    });
  }

  private of(runId: RunId): RunState {
    let s = this.state.get(runId);
    if (s === undefined) {
      s = { lastRemindedMs: null, answeringReminder: false };
      this.state.set(runId, s);
    }
    return s;
  }
}
