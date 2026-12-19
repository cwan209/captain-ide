// A CAPTAIN_HOME the TS daemon wrote, for trying rehearse.ts without a real install: a draft tree
// with comments, an approved tree with a finished and a running task, asks, Captain messages.
// The daemon is SIGKILLed at the end, so runs are still "live" in the DB, as in a real switch.
//
//   CAPTAIN_BLACKBOX_IMPL=ts node test/migration/seed.ts <out-dir>
import { cpSync } from 'node:fs';
import { resolve } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { world } from '../blackbox/harness.ts';

const out = resolve(process.argv[2] ?? 'seed-home');
const w = await world({ agents: { captain: 'captain', worker: 'silent-work' } });

const { task: draft } = await w.capJson<{ task: Task }>`task new ${'Draft: blog launch'}`;
const { task: d1 } = await w.capJson<{
  task: Task;
}>`task new ${'Pick a theme'} --parent ${draft.id}`;
await w.capJson`task new ${'Write the about page'} --parent ${draft.id}`;
await w.cap`comment add ${d1.id} --field title --quote ${'theme'} --body ${'Dark or light?'}`;

const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
const kids: Task[] = [];
for (const title of ['Pick a store', 'Wire it in']) {
  kids.push(
    (await w.capJson<{ task: Task }>`task new ${title} --parent ${root.id} --phase approved`).task,
  );
}
const first = kids[0];
if (first === undefined) throw new Error('no child');
const { run } = await w.capJson<{ run: Run }>`run start ${first.id}`;
await w.capJson`ask create ${'Which region?'} --task ${first.id}`.catch(() => undefined);
await w.capJson`captain send ${'hello from the seed'}`.catch(() => undefined);
await new Promise((r) => setTimeout(r, 3000));
process.stdout.write(`run ${run.id} left running\n`);
await w.daemon.kill9();
cpSync(w.home, out, { recursive: true });
process.stdout.write(`seeded ${out} (workspace ${w.repo})\n`);
// The world (its repo, the workspace) stays: the rehearsal reads it, like a real install.
process.exit(0);
