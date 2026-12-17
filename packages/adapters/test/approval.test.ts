import { describe, expect, test } from 'vitest';
import {
  MAX_APPROVAL_CONTENT,
  OUTSIDE_SANDBOX_MARK,
  approvalBody,
  isOutsideSandbox,
} from '../src/claude-code/approval.ts';

describe('permission card body (#131)', () => {
  test('a short one-line command is already all in the summary', () => {
    expect(approvalBody('Bash', { command: 'rm -rf build' }, 'Bash: rm -rf build')).toBe(
      'Bash: rm -rf build',
    );
  });

  test('a multi-line command is shown whole, with what Claude says it is for', () => {
    const command = 'cd app &&\n  npm publish --tag next';
    const body = approvalBody('Bash', { command, description: 'Publish' }, 'Bash: cd app &&');
    expect(body).toBe(['Bash: cd app &&', '', command, '(Publish)'].join('\n'));
  });

  test('a command that leaves the sandbox is marked first', () => {
    const input = { command: 'curl https://example.com', dangerouslyDisableSandbox: true };
    expect(isOutsideSandbox('Bash', input)).toBe(true);
    const body = approvalBody('Bash', input, 'Bash: curl https://example.com');
    expect(body).toBe(`${OUTSIDE_SANDBOX_MARK}Bash: curl https://example.com`);
    expect(isOutsideSandbox('Bash', { command: 'ls' })).toBe(false);
  });

  test('Write shows the content to be written', () => {
    const body = approvalBody(
      'Write',
      { file_path: '/repo/a.ts', content: 'export const a = 1;\n' },
      'Write: /repo/a.ts',
    );
    expect(body).toBe('Write: /repo/a.ts\n\nexport const a = 1;\n');
  });

  test('Edit and MultiEdit show a diff', () => {
    expect(
      approvalBody(
        'Edit',
        { file_path: '/repo/a.ts', old_string: 'a = 1', new_string: 'a = 2' },
        'Edit: /repo/a.ts',
      ),
    ).toBe('Edit: /repo/a.ts\n\n- a = 1\n+ a = 2');
    expect(
      approvalBody(
        'MultiEdit',
        {
          file_path: '/repo/a.ts',
          edits: [
            { old_string: 'x', new_string: 'y' },
            { old_string: 'p\nq', new_string: 'r' },
          ],
        },
        'MultiEdit: /repo/a.ts',
      ),
    ).toBe('MultiEdit: /repo/a.ts\n\n- x\n+ y\n…\n- p\n- q\n+ r');
  });

  test('other tools show their input', () => {
    expect(
      approvalBody('mcp__jira__create', { project: 'KAN', title: 'x' }, 'mcp__jira__create'),
    ).toBe('mcp__jira__create\n\n{\n  "project": "KAN",\n  "title": "x"\n}');
  });

  test('a large write is cut, and the card says how much is left out', () => {
    const content = 'x'.repeat(MAX_APPROVAL_CONTENT + 50);
    const body = approvalBody('Write', { file_path: '/a', content }, 'Write: /a');
    expect(body.endsWith('… (50 more characters not shown)')).toBe(true);
    expect(body.length).toBeLessThan(MAX_APPROVAL_CONTENT + 100);
  });
});
