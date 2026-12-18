// #17: capi CLI cold start. Target < 100 ms (§9.3). The assertion is looser so a slow CI runner doesn't
// flake; the measured median is printed so a regression shows up before it crosses the line.
import { execFileSync } from 'node:child_process';
import { afterEach, expect, test } from 'vitest';
import { capiCommand, closeAllWorlds, world } from '../../harness.ts';

afterEach(closeAllWorlds);

function medianMs(run: () => void, n = 9): number {
  const times: number[] = [];
  for (let i = 0; i < n; i++) {
    const t0 = performance.now();
    run();
    times.push(performance.now() - t0);
  }
  times.sort((a, b) => a - b);
  return times[Math.floor(n / 2)] ?? Infinity;
}

test('capi starts fast: help without a daemon, whoami round trip with one', async () => {
  const w = await world({ daemon: 'stub' });
  const env = { ...w.env };
  const help = medianMs(() =>
    execFileSync(capiCommand()[0], [...capiCommand()[1], 'help', '--json'], { env }),
  );
  // The stub daemon lives in this process, so the round trip must not block its event loop.
  const whoami = await new Promise<number>((resolve) => {
    const times: number[] = [];
    const once = (): void => {
      const t0 = performance.now();
      void w.cap`whoami --json`.then(() => {
        times.push(performance.now() - t0);
        if (times.length < 9) once();
        else resolve(times.sort((a, b) => a - b)[4] ?? Infinity);
      });
    };
    once();
  });
  process.stdout.write(
    `capi cold start (median of 9): help ${help.toFixed(0)} ms, whoami ${whoami.toFixed(0)} ms\n`,
  );
  expect(help).toBeLessThan(250);
  expect(whoami).toBeLessThan(300);
});
