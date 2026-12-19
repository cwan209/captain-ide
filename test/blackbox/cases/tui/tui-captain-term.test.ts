// `^b t` in `capi tui`: Captain's chat ↔ its real Claude Code terminal, the same session either
// way (web Ctrl+`). Runs with CAPTAIN_BLACKBOX_REAL=1.
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

interface Status {
  run: Run | null;
  mode: string;
  pendingTurns: number;
}

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

// The old TS TUI's chat ⇄ terminal switch. The Rust capi has no chat: Captain is a terminal pane.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: Captain terminal',
  { timeout: 120_000 },
  () => {
    test('^b t opens the same Captain session in a terminal, typing reaches it, ^b t goes back', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      await w.capJson`captain send ${'hello'}`;
      const before = await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.run?.state === 'idle' && s.run.sessionRef !== null ? s.run : undefined;
      });
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('还没有任务');

      tui.write(`${CTRL_B}t`);
      await tui.waitFor('captain · 终端');
      const term = await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
      });
      // The same conversation, resumed in a pty, not a new one.
      expect(term.id).not.toBe(before.id);
      expect(term.sessionRef).toBe(before.sessionRef);
      expect(term.takenOver).toBe(true);
      await tui.waitFor('^b t 回聊天');

      // Keys go to Captain's pty while the panel has focus.
      tui.write('typed into captain\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('typed into captain'))
          ? true
          : undefined,
      );
      // ^b o leaves the terminal without closing it; ^b o goes back in.
      tui.write(`${CTRL_B}o`);
      tui.write('j');
      expect(w.agentLog().some((e) => e.t === 'input' && String(e['text']) === 'j')).toBe(false);
      tui.write(`${CTRL_B}o`);

      tui.write(`${CTRL_B}t`);
      const back = await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.mode === 'headless' && s.run?.state === 'idle' ? s.run : undefined;
      });
      expect(back.sessionRef).toBe(before.sessionRef);
      await tui.waitFor((s) => !s.includes('captain · 终端') && s.includes('跟 captain'));
      // The header follows Captain's run state (a run event), not only captain events.
      await w.capJson`captain send ${'and again'}`;
      await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.run?.state === 'idle' && s.pendingTurns === 0 ? true : undefined;
      });
      await tui.waitFor('captain 💤');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('chat header shows model and last checkpoint; ^b r shows the raw tool calls', async () => {
      const w = await world({ agents: { captain: 'captain-asks' } });
      // A tool call in the current session, and a checkpoint that does not rotate it away.
      await w.capJson`captain send ${'need a decision'}`;
      await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.run?.state === 'idle' ? true : undefined;
      });
      await w.capJson`captain checkpoint --note ${'nothing pending'} --rotate false`;
      const tui = ptyCapi(w, ['tui']);
      const screen = await tui.waitFor('checkpoint 刚刚');
      expect(screen).toMatch(/captain 💤 · \w+ · .*checkpoint 刚刚/);
      tui.write(`${CTRL_B}r`);
      await tui.waitFor('captain 原始事件');
      await tui.waitFor('回合结束');
      await tui.waitFor('tool  Bash');
      tui.write('q');
      await tui.waitFor((s) => !s.includes('captain 原始事件'));
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
