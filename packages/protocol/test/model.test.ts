import { describe, expect, test } from 'vitest';
import {
  ActorSchema,
  ANSWER_IN_TERMINAL,
  decidableInCaptain,
  AgentEventSchema,
  CaptainError,
  canTransition,
  ERROR_EXIT_CODES,
  isLive,
  isTerminal,
  newId,
  RouteToSchema,
  RUN_TRANSITIONS,
  RunStateSchema,
  TaskPatchSchema,
  TopicSchema,
  type RunState,
} from '../src/index.ts';

describe('run state machine', () => {
  test('every state is reachable from queued', () => {
    const seen = new Set<RunState>(['queued']);
    const queue: RunState[] = ['queued'];
    for (let s = queue.shift(); s !== undefined; s = queue.shift()) {
      for (const n of RUN_TRANSITIONS[s]) {
        if (!seen.has(n)) {
          seen.add(n);
          queue.push(n);
        }
      }
    }
    expect([...seen].sort()).toEqual([...RunStateSchema.options].sort());
  });

  test('terminal states, no self loops, a live run can always be killed', () => {
    expect(RunStateSchema.options.filter(isTerminal).sort()).toEqual([
      'exited',
      'interrupted',
      'killed',
    ]);
    for (const s of RunStateSchema.options) {
      expect(canTransition(s, s), s).toBe(false);
      if (isLive(s)) expect(canTransition(s, 'killed'), s).toBe(true);
    }
    expect(canTransition('idle', 'stuck')).toBe(false);
  });
});

describe('schemas', () => {
  test('actors and routes', () => {
    const runId = newId('run');
    expect(ActorSchema.safeParse('user').success).toBe(true);
    expect(ActorSchema.safeParse(`run:${runId}`).success).toBe(true);
    expect(ActorSchema.safeParse('run:r_123').success).toBe(false);
    expect(ActorSchema.safeParse(`token:${newId('token')}`).success).toBe(true);
    expect(RouteToSchema.safeParse(`leader:${runId}`).success).toBe(true);
    expect(RouteToSchema.safeParse('leader:someone').success).toBe(false);
  });

  test('topics', () => {
    expect(TopicSchema.safeParse('run').success).toBe(true);
    expect(TopicSchema.safeParse(`task:${newId('task')}`).success).toBe(true);
    expect(TopicSchema.safeParse('task:t_7f3a').success).toBe(false);
  });

  test('task patch must change something', () => {
    expect(TaskPatchSchema.safeParse({}).success).toBe(false);
    expect(TaskPatchSchema.safeParse({ intent: 'verify' }).success).toBe(true);
  });

  test('agent events', () => {
    const samples = [
      { t: 'session_started', sessionRef: 'abc', source: 'resume' },
      { t: 'user_input', text: 'hi', msgId: 'm1', midTurn: true, origin: 'user' },
      {
        t: 'tool_call',
        name: 'Bash',
        summary: 'gh pr create → o/r#12',
        ok: true,
        refs: [{ kind: 'pr', value: 'o/r#12' }],
      },
      { t: 'turn_ended', lastMessage: 'done', backgroundWork: false },
      { t: 'needs_approval', requestId: 'p1', tool: 'Bash', detail: 'rm -rf build' },
      { t: 'error', kind: 'rate_limit', message: '429', retryable: true },
      {
        t: 'usage',
        source: 'statusline',
        estimate: true,
        costUsd: 0.12,
        ctxTokens: 62000,
        ctxWindow: 1000000,
        ctxPct: 15,
      },
      { t: 'blocked', kind: 'workspace_trust' },
      { t: 'session_ended', reason: 'prompt_input_exit' },
    ];
    for (const s of samples) expect(AgentEventSchema.safeParse(s).success, s.t).toBe(true);
    expect(AgentEventSchema.safeParse({ t: 'turn_ended' }).success).toBe(false);
    expect(AgentEventSchema.safeParse({ t: 'user_input', text: 'x' }).success).toBe(false);
    expect(AgentEventSchema.safeParse({ t: 'usage', costUsd: 1 }).success).toBe(false);
    expect(AgentEventSchema.safeParse({ t: 'raw_claude_field' }).success).toBe(false);
  });
});

describe('errors', () => {
  test('exit codes stay within the documented set', () => {
    for (const code of Object.values(ERROR_EXIT_CODES)) {
      expect(code).toBeGreaterThanOrEqual(1);
      expect(code).toBeLessThanOrEqual(9);
    }
  });

  test('body round trip', () => {
    const e = new CaptainError('conflict', 'stale version', 're-read and retry', { current: 8 });
    const back = CaptainError.fromBody(e.toBody());
    expect(back.exitCode).toBe(4);
    expect(back.data).toEqual({ current: 8 });
  });
});

describe('permission asks only the terminal can answer', () => {
  test('a body ending in ANSWER_IN_TERMINAL is not decidable in Captain; other kinds never are', () => {
    expect(decidableInCaptain({ kind: 'permission', body: 'Bash: rm -rf build' })).toBe(true);
    expect(
      decidableInCaptain({
        kind: 'permission',
        body: `Bash: rm -rf build\n\n${ANSWER_IN_TERMINAL}`,
      }),
    ).toBe(false);
    expect(decidableInCaptain({ kind: 'question', body: 'Which store?' })).toBe(false);
  });
});
