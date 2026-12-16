import { describe, expect, test } from 'vitest';
import { decisionOf } from '../src/local/hook.ts';

describe('PreToolUse: a Bash retry outside the sandbox asks the person (Luke 12/16)', () => {
  const reply = (decision: unknown) =>
    JSON.stringify({ hookSpecificOutput: { hookEventName: 'PermissionRequest', decision } });

  test('the person’s decision in Captain becomes PreToolUse’s', () => {
    expect(decisionOf(reply({ behavior: 'allow' })).permissionDecision).toBe('allow');
    expect(decisionOf(reply({ behavior: 'deny', message: 'no' }))).toEqual({
      permissionDecision: 'deny',
      permissionDecisionReason: 'no',
    });
  });

  test('no decision (daemon unreachable, timed out): Claude asks in its own dialog', () => {
    expect(decisionOf(undefined).permissionDecision).toBe('ask');
    expect(decisionOf('not json').permissionDecision).toBe('ask');
  });
});
