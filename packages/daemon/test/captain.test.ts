import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import type { AgentEvent, CaptainMessage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { Chat } from '../src/domains/captain/index.ts';
import { startTest, tmpHome, until } from './helpers.ts';

// The harness's fake agent, run as `claude` (referenced by path only, like the black-box harness).
const FAKE_AGENT = resolve(import.meta.dirname, '../../../test/fake-agent/main.ts');

describe('Chat: turn assembly', () => {
  const ev = (e: AgentEvent) => e;

  test('a person turn: input, tool calls and text land in it; Stop does not repeat the answer', () => {
    const chat = new Chat();
    const { turnId, wire, row } = chat.input('user', 'what is blocked?');
    expect(wire).toBe('what is blocked?');
    expect(row).toMatchObject({ turnId, origin: 'user', kind: 'user_text' });
    const rows = [
      ...chat.onEvent(ev({ t: 'user_input', text: wire, midTurn: false })),
      ...chat.onEvent(ev({ t: 'tool_call', name: 'Bash', summary: 'capi task tree', ok: true })),
      ...chat.onEvent(ev({ t: 'assistant_text', text: 'Nothing is blocked.' })),
      ...chat.onEvent(
        ev({ t: 'turn_ended', lastMessage: 'Nothing is blocked.', backgroundWork: false }),
      ),
    ];
    expect(rows.map((r) => [r.turnId === turnId, r.origin, r.kind, r.body])).toEqual([
      [true, 'user', 'tool_call', 'capi task tree'],
      [true, 'user', 'assistant_text', 'Nothing is blocked.'],
    ]);
    expect(chat.pendingTurns).toBe(0);
    // The stream's copy of the answer, arriving after Stop, is not a new turn.
    expect(chat.onEvent(ev({ t: 'assistant_text', text: 'Nothing is blocked.' }))).toEqual([]);
  });

  test('agent input is tagged; output before its user_input still lands in its turn', () => {
    const chat = new Chat();
    const a = chat.input('agent', 'Run r_1 ended: exited.');
    expect(a.wire).toBe('[agent] Run r_1 ended: exited.');
    const rows = chat.onEvent(ev({ t: 'assistant_text', text: 'noted' }));
    expect(rows).toEqual([
      { turnId: a.turnId, origin: 'agent', kind: 'assistant_text', body: 'noted' },
    ]);
    expect(chat.sayTurn()).toBe(a.turnId);
  });

  test('a message merged into the running turn is answered by it', () => {
    const chat = new Chat();
    const one = chat.input('user', 'one');
    const two = chat.input('user', 'two');
    chat.onEvent(ev({ t: 'user_input', text: 'one', midTurn: false }));
    chat.onEvent(ev({ t: 'user_input', text: 'two', midTurn: true }));
    const rows = chat.onEvent(ev({ t: 'turn_ended', lastMessage: 'both', backgroundWork: false }));
    expect(rows).toEqual([
      { turnId: one.turnId, origin: 'user', kind: 'assistant_text', body: 'both' },
    ]);
    expect(two.turnId).not.toBe(one.turnId);
    expect(chat.pendingTurns).toBe(0);
  });

  test('inputs Captain takes as one prompt are not recorded as the person typing (#194)', () => {
    const chat = new Chat();
    const done = chat.input('agent', 'Task t_1 "docs" is now done (by system).');
    const comments = chat.input('system', '[plan comments] The user commented on the plan:\n• x');
    const mine = chat.input('user', 'how is it going?');
    const merged = [done.wire, comments.wire, mine.wire].join('\n');
    expect(chat.onEvent(ev({ t: 'user_input', text: merged, midTurn: false }))).toEqual([]);
    const rows = chat.onEvent(ev({ t: 'turn_ended', lastMessage: 'fine', backgroundWork: false }));
    // The person's input owns the answer; the others were answered by the same turn.
    expect(rows).toEqual([
      { turnId: mine.turnId, origin: 'user', kind: 'assistant_text', body: 'fine' },
    ]);
    expect(chat.pendingTurns).toBe(0);
    // A tagged prompt the daemon no longer knows (its input was reset) is still not the person.
    const stray = chat.onEvent(
      ev({ t: 'user_input', text: '[agent] Run r_2 ended.', midTurn: false }),
    );
    expect(stray).toMatchObject([{ origin: 'agent', kind: 'user_text', body: 'Run r_2 ended.' }]);
  });

  test('unprompted output is one system turn until Stop', () => {
    const chat = new Chat();
    const a = chat.onEvent(ev({ t: 'tool_call', name: 'Bash', summary: 'capi task tree' }));
    const b = chat.onEvent(ev({ t: 'assistant_text', text: 'checked' }));
    const c = chat.onEvent(ev({ t: 'turn_ended', lastMessage: 'checked', backgroundWork: false }));
    expect(a[0]?.origin).toBe('system');
    expect(b[0]?.turnId).toBe(a[0]?.turnId);
    expect(c).toEqual([]);
    const d = chat.onEvent(ev({ t: 'tool_call', name: 'Bash', summary: 'ls' }));
    expect(d[0]?.turnId).not.toBe(a[0]?.turnId);
  });

  test('typed in the terminal: a person turn of its own; interrupt closes a turn', () => {
    const chat = new Chat();
    const rows = chat.onEvent(ev({ t: 'user_input', text: 'hi from the TUI', midTurn: false }));
    expect(rows).toMatchObject([{ origin: 'user', kind: 'user_text', body: 'hi from the TUI' }]);
    const end = chat.onEvent(ev({ t: 'turn_ended', lastMessage: 'hello', backgroundWork: false }));
    expect(end).toMatchObject([{ turnId: rows[0]?.turnId, kind: 'assistant_text', body: 'hello' }]);
    const x = chat.input('user', 'long job');
    expect(chat.onEvent(ev({ t: 'interrupted' }))).toEqual([
      { turnId: x.turnId, origin: 'user', kind: 'event', body: 'interrupted' },
    ]);
  });
});

describe('Captain with the fake agent', () => {
  const cleanups: (() => Promise<void> | void)[] = [];
  afterEach(async () => {
    for (const c of cleanups.splice(0).reverse()) await c();
  });

  function scripts(): string {
    const dir = mkdtempSync('/tmp/cpt-sc-');
    cleanups.push(() => {
      rmSync(dir, { recursive: true, force: true });
    });
    writeFileSync(
      join(dir, 'captain.yaml'),
      [
        'reply: "You said: {input}"',
        'steps:',
        '  - print: Looking at the tree.',
        '  - sh: echo three tasks',
        '  - stop: Hello, I am Captain.',
      ].join('\n'),
    );
    writeFileSync(join(dir, 'plain.yaml'), 'reply: "You said: {input}"\nsteps: []\n');
    writeFileSync(
      join(dir, 'slow.yaml'),
      ['reply: "You said: {input}"', 'steps:', '  - sh: sleep 30', '  - stop: Done.'].join('\n'),
    );
    return dir;
  }

  async function daemon(home: string, dir: string, script = 'captain', trusted = true) {
    const t = await startTest(home, {
      hostEnv: { FAKE_AGENT_SCRIPTS_DIR: dir, FAKE_AGENT_SCRIPT_CAPTAIN: script },
      runs: {
        fakeAgent: { entry: FAKE_AGENT, nodePath: process.execPath },
        graceMs: 3000,
        ...(trusted ? {} : { trust: () => Promise.resolve('untrusted' as const) }),
      },
    });
    return t;
  }

  const bodies = (items: readonly CaptainMessage[]) =>
    items.map((m) => `${m.origin}/${m.kind}: ${m.body}`);

  test('first message starts Captain; turns are filed by origin; a restart resumes it', async () => {
    const home = tmpHome();
    const dir = scripts();
    let t = await daemon(home, dir);
    cleanups.push(() => {
      rmSync(home, { recursive: true, force: true });
    });
    const cap = () => t.daemon.captain.service;
    expect(cap().status()).toMatchObject({ run: null, mode: 'off' });

    const sent = await cap().send('hello captain');
    expect(sent.outcome).toBe('delivered');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body === 'Hello, I am Captain.'),
      10_000,
      'first answer',
    );
    const run = t.daemon.runs.service.get(sent.runId);
    expect(run.role).toBe('captain');
    expect(cap().status().mode).toBe('headless');

    await until(() => cap().status().run?.state === 'idle', 5000, 'idle');
    await cap().send('second');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body === 'You said: second'),
      10_000,
      'second answer',
    );

    void cap().notify('agent', 'Run r_1234 (worker) ended: exited.');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.origin === 'agent' && m.kind === 'assistant_text'),
      10_000,
      'agent turn answered',
    );
    const said = cap().say(sent.runId, 'PR #12 is green.');
    expect(said.message).toMatchObject({ origin: 'captain_say', kind: 'assistant_text' });

    const before = bodies(cap().history({}).items);
    expect(before).toEqual(
      expect.arrayContaining([
        'user/user_text: hello captain',
        'user/assistant_text: Looking at the tree.',
        'user/tool_call: Bash: echo three tasks',
        'user/assistant_text: Hello, I am Captain.',
        'user/user_text: second',
        'agent/user_text: Run r_1234 (worker) ended: exited.',
        'agent/assistant_text: You said: [agent] Run r_1234 (worker) ended: exited.',
        'captain_say/assistant_text: PR #12 is green.',
      ]),
    );

    // Shut down (launchd restart) and start again: history intact, Captain resumed, same session.
    await t.daemon.shutdown('test');
    t = await daemon(home, dir);
    const resumed = await until(
      () => {
        const s = cap().status();
        return s.run !== null && s.run.id !== sent.runId && s.run.state === 'idle' ? s.run : false;
      },
      10_000,
      'resumed',
    );
    expect(resumed.resumedFrom).toBe(sent.runId);
    expect(resumed.sessionRef).toBe(run.sessionRef);
    expect(bodies(cap().history({}).items)).toEqual(expect.arrayContaining(before));
    // Resumed without a first message: no turn was spent on it.
    expect(cap().status().pendingTurns).toBe(0);
    await cap().send('still there?');
    await until(
      // A fresh fake process answers its first message with the script's steps again.
      () =>
        cap()
          .history({})
          .items.filter((m) => m.body === 'Hello, I am Captain.').length === 2,
      10_000,
      'answer after resume',
    );
    // The result line follows the Stop hook, so it can land a moment after the answer.
    const raw = await until(
      async () => {
        const r = await cap().raw({});
        return r.events.some((e) => (e.data as { type?: string }).type === 'result') ? r : false;
      },
      5000,
      'raw result event',
    );
    expect(raw.runId).toBe(resumed.id);
    expect(raw.events[0]?.data).toMatchObject({ type: 'system', subtype: 'init' });
    await t.cleanup();
  }, 60_000);

  test('terminal on/off: same session in a pty, then back in the dock', async () => {
    const home = tmpHome();
    const t = await daemon(home, scripts(), 'plain');
    cleanups.push(() => t.cleanup());
    const cap = () => t.daemon.captain.service;
    const sent = await cap().send('hi');
    await until(() => cap().status().run?.state === 'idle', 10_000, 'idle');

    const on = await cap().terminal(true);
    expect(on.mode).toBe('terminal');
    expect(on.run.takenOver).toBe(true);
    expect(on.run.resumedFrom).toBe(sent.runId);
    // No first message in the pty: SessionStart makes it idle, so the reaper never calls it stuck.
    await until(
      () => t.daemon.runs.service.get(on.run.id).state === 'idle',
      10_000,
      'terminal Captain idle',
    );
    await expect(cap().send('from the dock')).rejects.toThrow(/open in a terminal/);

    const off = await cap().terminal(false);
    expect(off.mode).toBe('headless');
    expect(off.run.resumedFrom).toBe(on.run.id);
    expect(t.daemon.runs.service.get(on.run.id).state).toBe('killed');
    await until(() => cap().status().run?.state === 'idle', 10_000, 'idle again');
    await cap().send('back');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body === 'You said: back'),
      10_000,
      'answer in the dock again',
    );
  }, 60_000);

  test('switching to the terminal mid-turn carries the unanswered message over', async () => {
    const home = tmpHome();
    const t = await daemon(home, scripts(), 'slow');
    cleanups.push(() => t.cleanup());
    const cap = () => t.daemon.captain.service;
    await cap().send('make a vpn');
    await until(() => cap().status().run?.state === 'working', 10_000, 'working');

    const on = await cap().terminal(true);
    expect(
      cap()
        .history({})
        .items.some(
          (m) => m.kind === 'event' && m.body.includes('1 unanswered message carried over'),
        ),
    ).toBe(true);
    // The terminal session gets the cut-off request as its first message instead of sitting idle.
    // Without it the resumed session sat idle at an empty prompt (session_started:no_input).
    await until(
      () => {
        const r = t.daemon.runs.service.get(on.run.id);
        return r.state === 'working' && r.lastSignal === 'hook:UserPromptSubmit';
      },
      10_000,
      'terminal Captain working on the carried-over message',
    );
  }, 60_000);

  test('untrusted workspace: the terminal is refused before the dock Captain is stopped', async () => {
    const home = tmpHome();
    const t = await daemon(home, scripts(), 'plain', false);
    cleanups.push(() => t.cleanup());
    const cap = () => t.daemon.captain.service;
    const sent = await cap().send('hi');
    await until(() => cap().status().run?.state === 'idle', 10_000, 'idle');

    await expect(cap().terminal(true)).rejects.toThrow(/not been trusted/);
    expect(cap().status()).toMatchObject({ mode: 'headless', run: { id: sent.runId } });
    const queued = t.daemon.runs.service
      .list({ limit: 100 })
      .items.filter((r) => r.state === 'queued');
    expect(queued).toEqual([]);
    await cap().send('still here');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body === 'You said: still here'),
      10_000,
      'same Captain answers',
    );
  }, 60_000);

  test('a session Claude no longer has: resume fails once, then a fresh session', async () => {
    const home = tmpHome();
    const dir = scripts();
    let t = await daemon(home, dir, 'plain');
    cleanups.push(() => {
      rmSync(home, { recursive: true, force: true });
    });
    const cap = () => t.daemon.captain.service;
    const sent = await cap().send('hi');
    await until(() => cap().status().run?.state === 'idle', 10_000, 'idle');
    const lost = t.daemon.runs.service.get(sent.runId).sessionRef ?? '';
    await t.daemon.shutdown('test');
    // Claude dropped the session (cleared ~/.claude, another machine): --resume cannot open it.
    rmSync(join(tmpdir(), 'fake-agent-transcripts', `${lost}.jsonl`), { force: true });

    t = await daemon(home, dir, 'plain');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body.startsWith("Could not resume Captain's session")),
      10_000,
      'resume failure noted',
    );
    expect(cap().status().mode).toBe('off');
    const again = await cap().send('again');
    await until(
      () =>
        cap()
          .history({})
          .items.some((m) => m.body.startsWith('You said: again')),
      10_000,
      'fresh session answers',
    );
    const fresh = t.daemon.runs.service.get(again.runId);
    expect(fresh.resumedFrom).toBeNull();
    expect(fresh.sessionRef).not.toBe(lost);
    await t.cleanup();
  }, 60_000);
});
