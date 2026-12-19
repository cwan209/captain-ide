// The person's run-or-plan word (12/19) is a rule in the task-sizing skill. The daemon writes that
// skill once and keeps a file the person edited; a file still byte-for-byte an earlier default
// is brought up to date, else an install made before the rule never gets it. Rust daemon only:
// the frozen TS daemon never rewrites the file.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, REPO_ROOT, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const RULE = "## The person's word comes first";
const CURRENT = readFileSync(
  join(REPO_ROOT, 'rust/crates/captain-daemon/src/domains/captain/task_sizing.md'),
  'utf8',
);
/** The default as shipped until 12/19: today's without the new section. */
const EARLIER =
  CURRENT.slice(0, CURRENT.indexOf(RULE)) + CURRENT.slice(CURRENT.indexOf('## Simple'));

async function until(what: string, fn: () => boolean, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'task-sizing skill upgrade',
  { timeout: 90_000 },
  () => {
    test.each([
      ['an untouched earlier default is updated', EARLIER, CURRENT],
      ['an edited skill is kept', `${EARLIER}\n- Mine.\n`, `${EARLIER}\n- Mine.\n`],
    ])('%s', async (_name, before, after) => {
      const w = await world({ agents: { captain: 'captain' } });
      const skill = join(w.home, 'skills', 'task-sizing', 'SKILL.md');
      mkdirSync(join(w.home, 'skills', 'task-sizing'), { recursive: true });
      writeFileSync(skill, before);
      await w.capJson`captain send ${'hello'}`;
      const inputs = () =>
        w
          .agentLog()
          .filter((e) => e.t === 'input')
          .map((e) => String(e['text']));
      await until('the first message', () => inputs().length >= 1);
      expect(readFileSync(skill, 'utf8')).toBe(after);
      expect(inputs()[0]?.includes(RULE)).toBe(after === CURRENT);
    });
  },
);
