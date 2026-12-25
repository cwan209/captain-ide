// What the browser cases share: the Chrome to test with, and `capi` run as an agent.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import type { World } from './harness.ts';

function findChrome(): string | null {
  const env = process.env['CAPTAIN_BLACKBOX_CHROME'];
  if (env !== undefined && env !== '') return env;
  const pw = '/opt/pw-browsers';
  if (existsSync(pw)) {
    for (const d of readdirSync(pw).filter((n) => n.startsWith('chromium-'))) {
      for (const sub of ['chrome-linux64/chrome', 'chrome-linux/chrome']) {
        const p = join(pw, d, sub);
        if (existsSync(p)) return p;
      }
    }
  }
  for (const p of [
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ]) {
    if (existsSync(p)) return p;
  }
  return null;
}

export const CHROME = findChrome();

export interface Envelope<T> {
  ok: boolean;
  data?: T;
  error?: { code: string; message: string; hint?: string };
}

/** Run `capi …` as the worker (its run's identity) through the captain-exec fake agent. */
export function workerShell(w: World, run: Run) {
  let n = 0;
  return async <T>(cmd: string): Promise<{ code: number; env: Envelope<T> }> => {
    n += 1;
    const out = join(w.home, `..`, `worker-${String(n)}.json`);
    const done = `${out}.code`;
    await w.capJson`run send ${run.id} --text ${`RUN capi ${cmd} --json > ${out} 2>&1; echo $? > ${done}`}`;
    const end = Date.now() + 60_000;
    while (!existsSync(done) || readFileSync(done, 'utf8').trim() === '') {
      if (Date.now() > end) throw new Error(`worker did not run: ${cmd}`);
      await new Promise((r) => setTimeout(r, 100));
    }
    const code = Number(readFileSync(done, 'utf8').trim());
    const text = readFileSync(out, 'utf8');
    const line = text.split('\n').find((l) => l.startsWith('{"ok"'));
    if (line === undefined) throw new Error(`no envelope from capi ${cmd}: ${text}`);
    return { code, env: JSON.parse(line) as Envelope<T> };
  };
}
