import type { CaptainMessage } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { completions, isTerminalToggle, parseInput } from '../src/features/captain-dock/slash.ts';
import { dockItems, lastCall } from '../src/features/captain-dock/turns.ts';
import { defaultFixtures } from '../src/transport/mock/index.ts';

const messages = (): CaptainMessage[] => defaultFixtures().captain?.messages ?? [];

describe('dock rendering rules (§11)', () => {
  test("the person's turns are bubbles with tool calls folded; agent turns fold to one line", () => {
    const items = dockItems(messages(), false);
    expect(items.map((i) => i.kind)).toEqual([
      'note', // Captain started
      'bubble', // You
      'tools',
      'bubble', // Captain
      'folded', // the agent turn
      'bubble', // captain say, outside the fold
      'bubble',
      'tools',
      'bubble',
    ]);
    const folded = items[4];
    expect(folded).toMatchObject({ kind: 'folded', origin: 'agent' });
    if (folded?.kind === 'folded') expect(folded.title).toMatch(/ended: exited.* · 1 command$/);
    expect(items[5]).toMatchObject({ kind: 'bubble', who: 'captain', said: true });
    expect(items[7]).toMatchObject({ kind: 'tools', failed: 1 });
  });

  test('show all unfolds agent turns, labelling their input', () => {
    const items = dockItems(messages(), true);
    expect(items.some((i) => i.kind === 'folded')).toBe(false);
    const notes = items.flatMap((i) => (i.kind === 'note' ? [i.text] : []));
    expect(notes.some((t) => t.startsWith('[agent] Run'))).toBe(true);
  });
});

describe('slash commands', () => {
  test('ours map to methods; unknown ones pass through to Claude; text is text', () => {
    expect(parseInput('/run t_9c1d')).toMatchObject({
      kind: 'ours',
      command: { name: 'run', method: 'run.start' },
      arg: 't_9c1d',
    });
    expect(parseInput('/compact')).toEqual({ kind: 'passthrough', text: '/compact' });
    expect(parseInput('  hi ')).toEqual({ kind: 'text', text: 'hi' });
  });

  test('completion lists commands for a bare /prefix only', () => {
    expect(completions('/t').map((c) => c.name)).toEqual(['tasks', 'term']);
    expect(completions('/run t_1')).toEqual([]);
    expect(completions('hello')).toEqual([]);
    expect(completions('/').length).toBeGreaterThan(5);
  });

  test('Ctrl+` toggles the terminal; Cmd or Alt with it does not', () => {
    const k = { ctrlKey: true, metaKey: false, altKey: false, key: '`', code: 'Backquote' };
    expect(isTerminalToggle(k)).toBe(true);
    expect(isTerminalToggle({ ...k, metaKey: true })).toBe(false);
    expect(isTerminalToggle({ ...k, ctrlKey: false })).toBe(false);
  });
});

test('a fold line names its newest call; an MCP tool reads as connector: tool', () => {
  const row = (body: string) => ({ body }) as CaptainMessage;
  expect(lastCall([row('Bash: ls'), row('Bash: capi whoami --json')])).toBe(
    'Bash: capi whoami --json',
  );
  expect(lastCall([row('mcp__atlassian__searchJiraIssuesUsingJql: {"jql":"project = KAN"}')])).toBe(
    'atlassian: searchJiraIssuesUsingJql: {"jql":"project = KAN"}',
  );
  expect(lastCall([row(`Bash: ${'x'.repeat(200)}\nsecond line`)])).toHaveLength(80);
});
