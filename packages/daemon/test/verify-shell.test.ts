import { describe, expect, test } from 'vitest';
import { shellCommand } from '../src/domains/verify/shell.ts';

describe('verify shell commands', () => {
  test('a silent failure still says how it failed', async () => {
    const r = await shellCommand('test -f /nonexistent/MUST_EXIST', '/tmp', 5000);
    expect(r.ok).toBe(false);
    expect(r.output).toBe('(exit code 1)');
  });

  test('a pass carries only its own output', async () => {
    const r = await shellCommand('echo fine', '/tmp', 5000);
    expect(r).toEqual({ command: 'echo fine', ok: true, output: 'fine' });
  });
});
