import { describe, expect, test } from 'vitest';
import { preToolUseOutput } from '../src/local/hook.ts';

describe('PreToolUse: a Bash retry outside the sandbox asks the person (Luke 12/16)', () => {
  const bash = (input: Record<string, unknown>) => ({ tool_name: 'Bash', tool_input: input });

  test('leaving the sandbox becomes an ask, which Claude routes through PermissionRequest', () => {
    const out = preToolUseOutput(bash({ command: 'touch ~/x', dangerouslyDisableSandbox: true }));
    expect(JSON.parse(out ?? 'null')).toMatchObject({
      hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'ask' },
    });
  });

  test('sandboxed commands and other tools are left to Claude’s rules', () => {
    expect(preToolUseOutput(bash({ command: 'ls' }))).toBeNull();
    expect(preToolUseOutput({ tool_name: 'Write', tool_input: {} })).toBeNull();
    expect(preToolUseOutput('not json')).toBeNull();
  });
});
