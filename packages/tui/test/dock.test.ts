import type { CaptainMessage } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { chatLines, stripIds } from '../src/dock.ts';

let n = 0;
function msg(
  turn: string,
  origin: CaptainMessage['origin'],
  kind: CaptainMessage['kind'],
  body: string,
): CaptainMessage {
  n++;
  return {
    id: `cm_${String(n)}`,
    runId: 'r_00000000000000000000000000000001',
    turnId: turn,
    origin,
    kind,
    body,
    ok: null,
    createdAt: '2026-12-16T00:00:00.000Z',
  } as CaptainMessage;
}

const restart = (i: number): CaptainMessage[] => [
  msg(`s${String(i)}a`, 'system', 'event', `Captain resumed its session (r_d3fdc458, opus)`),
  msg(`s${String(i)}b`, 'system', 'event', 'Resumed after the daemon restarted'),
];
const checkpoint = (i: number): CaptainMessage[] => [
  msg(
    `c${String(i)}a`,
    'system',
    'user_text',
    'Checkpoint time (it has been a while). Run `capi captain checkpoint`',
  ),
  msg(`c${String(i)}a`, 'agent', 'tool_call', 'Bash: capi captain checkpoint'),
  msg(
    `c${String(i)}b`,
    'system',
    'user_text',
    'Continue from the checkpoint above. Nothing new has arrived yet.',
  ),
];

describe('captain chat lines', () => {
  test('a run of restarts and checkpoints folds to one line of counts, no ids', () => {
    const lines = chatLines([
      msg('u0', 'user', 'user_text', 'hi'),
      msg('u0', 'agent', 'assistant_text', 'hello'),
      ...[1, 2, 3, 4, 5, 6, 7].flatMap(restart),
      ...[1, 2, 3, 4].flatMap(checkpoint),
      ...restart(8),
      ...checkpoint(5),
      msg('u1', 'user', 'user_text', 'test'),
      msg('u1', 'agent', 'assistant_text', '收到'),
    ]);
    expect(lines).toEqual([
      { kind: 'you', text: 'hi' },
      { kind: 'captain', text: 'hello' },
      { kind: 'note', text: '后台：重启 ×8 · 换新会话 ×5' },
      { kind: 'you', text: 'test' },
      { kind: 'captain', text: '收到' },
    ]);
  });

  test('a lone system line stays, without the run id', () => {
    const lines = chatLines([...restart(1).slice(0, 1), msg('u', 'user', 'user_text', 'x')]);
    expect(lines[0]).toEqual({ kind: 'note', text: 'Captain resumed its session (opus)' });
  });

  test('stripIds drops task and run ids only', () => {
    expect(stripIds('on t_0123456789abcdef0123 (r_d3fdc458, haiku) ok')).toBe('on (haiku) ok');
    expect(stripIds('version 1.2 of a_b')).toBe('version 1.2 of a_b');
  });
});
