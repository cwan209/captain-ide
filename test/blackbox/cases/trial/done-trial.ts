// A finished trial to pick from, and git on the world's repository.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import type { World } from '../../harness.ts';

/** Git with no GIT_* from the caller: a hook's GIT_DIR must never point this at the real repo. */
export function git(cwd: string, ...args: string[]): string {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  ) as Record<string, string>;
  return execFileSync('git', args, { cwd, stdio: 'pipe', env }).toString().trim();
}

/** The commands Captain runs before a verifier; read at each check. */
export function verifyWith(w: World, command: string): void {
  writeFileSync(join(w.home, 'config.json'), JSON.stringify({ verify: { commands: [command] } }));
}

export async function doneTrial(
  w: World,
  phase = 'approved',
  command = 'test -f work.txt',
  acceptance = 'work.txt exists',
): Promise<{ task: Task; id: string }> {
  verifyWith(w, command);
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${acceptance} --size ${'M'} --phase ${phase}`;
  const started = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet:medium,haiku:high'} --budget ${'2'} --verifier ${'opus'}`;
  const id = started.trial?.id ?? '';
  const end = Date.now() + 120_000;
  while ((await w.capJson<{ state: string }>`trial show ${id}`).state !== 'done') {
    if (Date.now() > end) throw new Error(`trial ${id} never finished`);
    await new Promise((r) => setTimeout(r, 250));
  }
  return { task, id };
}
