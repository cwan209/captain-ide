import { describe, expect, test } from 'vitest';
import {
  isStreamJson,
  maybeHeadless,
  planCheckRuns,
  transcript,
} from '../src/shared/streamJson.ts';
import { bootScript, headlessScript } from '../src/transport/mock/fakePty.ts';
import { createMockTransport, fixtureId } from '../src/transport/mock/index.ts';

const RUN = { model: 'haiku', effort: null, cwd: '/w' };
const line = (e: unknown) => `${JSON.stringify(e)}\r\n`;

describe('stream-json logs', () => {
  test('a headless log is recognised; a terminal log is not; empty is undecided', () => {
    expect(isStreamJson(headlessScript(RUN).join(''))).toBe(true);
    expect(isStreamJson(bootScript(RUN).join(''))).toBe(false);
    expect(isStreamJson('')).toBeNull();
    expect(isStreamJson('\r\n  \r\n')).toBeNull();
    // A terminal that printed one JSON line first is still a terminal.
    expect(isStreamJson(`${line({ type: 'x' })}${bootScript(RUN).join('')}`)).toBe(false);
    // A stray stderr line among events does not flip it.
    expect(isStreamJson(`${headlessScript(RUN).join('')}warning: something\r\n`)).toBe(true);
  });

  test('reads as text, tool calls with their command, results, errors and the end', () => {
    const items = transcript(headlessScript(RUN).join(''));
    expect(items).toEqual([
      { kind: 'start', text: 'Session started · haiku' },
      { kind: 'text', text: 'Reading the split and the code it touches.' },
      { kind: 'tool', name: 'Bash', summary: 'capi plan show --json' },
      { kind: 'result', tool: 'Bash', text: '{"ok":true,"data":{}}', error: false },
      {
        kind: 'tool',
        name: 'Bash',
        summary: 'capi plan finding --kind missing_dep "Tree in the panel"',
      },
      { kind: 'result', tool: 'Bash', text: 'unknown flag', error: true },
      { kind: 'text', text: 'One finding: the tree needs the shell first.' },
      { kind: 'end', text: 'Turn done · 41.2 s · 5 turns · $0.0340', error: false },
    ]);
  });

  test('hook chatter is dropped; odd shapes and non-JSON lines do not throw', () => {
    const log = [
      line({ type: 'system', subtype: 'hook_started', hook_name: 'SessionStart' }),
      line({ type: 'system', subtype: 'hook_response', output: 'x' }),
      line({ type: 'assistant', message: { content: 'plain string content' } }),
      line({ type: 'assistant', message: { content: [{ type: 'thinking', thinking: '…' }] } }),
      line({
        type: 'user',
        message: {
          content: [
            { type: 'tool_result', tool_use_id: 'nope', content: [{ type: 'text', text: 'a' }] },
          ],
        },
      }),
      line({ type: 'assistant', message: { content: [{ type: 'tool_use', name: 'Read' }] } }),
      line({ type: 'result', subtype: 'error_max_turns', is_error: true }),
      line([1, 2]),
      'Error: spawn claude ENOENT\r\n',
    ].join('');
    expect(transcript(log)).toEqual([
      { kind: 'text', text: 'plain string content' },
      { kind: 'result', tool: 'tool', text: 'a', error: false },
      { kind: 'tool', name: 'Read', summary: '' },
      { kind: 'end', text: 'Turn ended with an error (error_max_turns)', error: true },
      { kind: 'other', text: '[1,2]' },
      { kind: 'other', text: 'Error: spawn claude ENOENT' },
    ]);
  });

  test('verifier and Captain runs may be headless; workers and leaders never', () => {
    expect(maybeHeadless({ role: 'verifier' })).toBe(true);
    expect(maybeHeadless({ role: 'captain' })).toBe(true);
    expect(maybeHeadless({ role: 'worker' })).toBe(false);
    expect(maybeHeadless({ role: 'leader' })).toBe(false);
  });
});

describe('plan check runs', () => {
  const a = fixtureId('r', 1);
  const b = fixtureId('r', 2);
  test('are the runs the task log names in a plan check note', () => {
    const history = [
      { text: `note: plan check started (haiku, run r_${a.slice(-8)})` },
      { text: `run ${b.slice(-8)} created` },
      { text: `note: someone wrote run r_${b.slice(-8)} somewhere` },
    ];
    expect(planCheckRuns(history, [{ id: a }, { id: b }])).toEqual(new Set([a]));
  });

  test('the mock has one, with a stream-json log and the note on its task', async () => {
    const t = createMockTransport({ latencyMs: 0 });
    const task = fixtureId('t', 15);
    const { items: runs } = await t.call('run.list', { taskId: task });
    const { items: history } = await t.call('task.history', { id: task });
    const checks = planCheckRuns(history, runs);
    expect(checks.size).toBe(1);
    const [id] = [...checks];
    if (id === undefined) throw new Error('no plan check run');
    const log = await t.call('run.log', { id });
    const text = new TextDecoder().decode(Uint8Array.from(atob(log.data), (c) => c.charCodeAt(0)));
    expect(isStreamJson(text)).toBe(true);
  });
});
