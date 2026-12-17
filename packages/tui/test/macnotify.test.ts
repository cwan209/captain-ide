import { describe, expect, test } from 'vitest';
import { macNotifier, NOTIFIER_SCRIPT, notifierPaths } from '../src/macnotify.ts';

function fakeMac(fail: { osacompile?: boolean; open?: boolean } = {}) {
  const files = new Map<string, string>();
  const calls: string[][] = [];
  const notify = macNotifier({
    home: '/h/.captain',
    run: (cmd, args) => {
      calls.push([cmd, ...args]);
      if (cmd === 'osacompile') {
        if (fail.osacompile === true) return Promise.reject(new Error('no osacompile'));
        files.set(args[1] ?? '', 'app');
      }
      if (cmd === 'open' && fail.open === true) return Promise.reject(new Error('no open'));
      return Promise.resolve();
    },
    exists: (p) => files.has(p),
    readText: (p) => files.get(p) ?? null,
    writeText: (p, t) => {
      files.set(p, t);
    },
    mkdir: () => undefined,
  });
  return { notify, files, calls };
}

const P = notifierPaths('/h/.captain');

describe('Terminal.app notifier (#184)', () => {
  test('builds the applet once, then opens it with the text in a file beside it', async () => {
    const m = fakeMac();
    await m.notify('✅ A 完成');
    await m.notify('🙋 B 等你：\x1b]0;x\x07');
    expect(m.calls.filter((c) => c[0] === 'osacompile')).toEqual([
      ['osacompile', '-o', P.app, P.script],
    ]);
    expect(m.calls.filter((c) => c[0] === 'open')).toHaveLength(2);
    expect(m.calls.at(-1)).toEqual(['open', '-g', '-n', P.app]);
    // Control characters never reach the notice; the script source never holds the text.
    expect(m.files.get(P.notice)).toBe('🙋 B 等你： ]0;x ');
    expect(m.files.get(P.script)).toBe(NOTIFIER_SCRIPT);
    expect(NOTIFIER_SCRIPT).not.toContain('等你');
  });

  test('an applet from an older script is built again', async () => {
    const m = fakeMac();
    m.files.set(P.app, 'app');
    m.files.set(P.stamp, 'old');
    await m.notify('x');
    expect(m.calls[0]?.[0]).toBe('osacompile');
  });

  test('without the applet it falls back to osascript (Script Editor)', async () => {
    const m = fakeMac({ osacompile: true });
    await m.notify('x');
    await m.notify('y');
    expect(m.calls.map((c) => c[0])).toEqual(['osacompile', 'osascript', 'osascript']);
    const n = fakeMac({ open: true });
    await n.notify('x');
    expect(n.calls.map((c) => c[0])).toEqual(['osacompile', 'open', 'osascript']);
  });
});
