// Exploratory round 3 (12/23): Git LFS keeps large files beside git, behind the person's login. A
// new task starts from what was merged on origin, so its first checkout has to download, and what a
// task adds has to be uploaded, which Git LFS does in a hook that Captain does not run.
import { execFileSync, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

interface Batch {
  operation: string;
  objects: { oid: string; size: number }[];
}

/** The part of an LFS server that git-lfs uses, behind a login. */
async function lfsServer() {
  const files = new Map<string, Buffer>();
  const authorization = `Basic ${Buffer.from('luke:secret').toString('base64')}`;
  const server = createServer((req, res) => {
    const parts: Buffer[] = [];
    req.on('data', (d: Buffer) => parts.push(d));
    req.on('end', () => {
      const body = Buffer.concat(parts);
      const answer = (code: number, data: unknown) =>
        res
          .writeHead(code, {
            'Content-Type': 'application/vnd.git-lfs+json',
            ...(code === 401 ? { 'LFS-Authenticate': 'Basic realm="lfs"' } : {}),
          })
          .end(JSON.stringify(data));
      if (req.headers.authorization !== authorization) return answer(401, {});
      const oid = /^\/files\/(\w+)$/.exec(req.url ?? '')?.[1];
      if (oid !== undefined && req.method === 'PUT') {
        files.set(oid, body);
        return res.writeHead(200).end();
      }
      if (oid !== undefined) return res.writeHead(200).end(files.get(oid));
      if (!(req.url ?? '').endsWith('/objects/batch')) return answer(404, {});
      const { operation, objects } = JSON.parse(body.toString()) as Batch;
      const link = (o: { oid: string }) => ({
        href: `${url()}/files/${o.oid}`,
        header: { Authorization: authorization },
      });
      return answer(200, {
        transfer: 'basic',
        objects: objects.map((o) => {
          if (operation === 'download') return { ...o, actions: { download: link(o) } };
          return files.has(o.oid) ? o : { ...o, actions: { upload: link(o) } };
        }),
      });
    });
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const url = () => `http://127.0.0.1:${String((server.address() as AddressInfo).port)}`;
  return { files, url: url(), close: () => server.close() };
}

let stop: (() => void) | undefined;
afterEach(async () => {
  await closeAllWorlds();
  stop?.();
});

const usable =
  IMPL !== 'ts' && realDaemonAvailable() && spawnSync('git', ['lfs', 'version']).status === 0;

test.skipIf(!usable)(
  'a task starts on LFS files only origin has, and its own reach origin',
  { timeout: 120_000 },
  async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-more', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const lfs = await lfsServer();
    stop = lfs.close;
    // Not execFileSync for what talks to the server: it runs in this process.
    const { execFile } = await import('node:child_process');
    const git = (cwd: string, ...args: string[]) =>
      new Promise<string>((ok, bad) =>
        execFile('git', args, { cwd, env: { ...process.env, ...w.env } }, (e, out, err) => {
          if (e === null) ok(out.trim());
          else bad(new Error(`git ${args.join(' ')}: ${err}`));
        }),
      );
    const useLfs = async (dir: string) => {
      await git(dir, 'lfs', 'install', '--local');
      await git(dir, 'config', 'lfs.url', lfs.url);
      const login = '!f() { echo username=luke; echo password=secret; }; f';
      await git(dir, 'config', 'credential.helper', login);
    };
    await useLfs(w.repo);
    // Every task's file is a large one here: the fake worker adds <task>.txt.
    writeFileSync(join(w.repo, '.gitattributes'), 't_*.txt filter=lfs diff=lfs merge=lfs -text\n');
    writeFileSync(join(w.repo, 't_old.txt'), 'old\n');
    await git(w.repo, 'add', '-A');
    await git(w.repo, 'commit', '-q', '-m', 'Large files');
    await git(w.repo, 'push', '-q', 'origin', 'HEAD:main');
    const mate = join(w.home, '..', 'mate');
    execFileSync('git', ['clone', '-q', '-c', 'filter.lfs.smudge=', w.remote, mate], {
      env: { ...process.env, ...w.env, GIT_LFS_SKIP_SMUDGE: '1' },
    });
    await useLfs(mate);
    appendFileSync(join(mate, 't_mate.txt'), 'only on origin\n');
    await git(mate, 'add', 't_mate.txt');
    await git(mate, '-c', 'user.name=m', '-c', 'user.email=m@x.invalid', 'commit', '-qm', 'Mate');
    await git(mate, 'push', '-q', 'origin', 'HEAD:main');

    const { task } = await w.capJson<{
      task: { id: string };
    }>`task new Greeting --phase approved --brief hi --acceptance ok`;
    await w.capJson`run start ${task.id}`;
    const dir = join(w.home, 'worktrees', task.id);
    expect(readFileSync(join(dir, 't_mate.txt'), 'utf8')).toBe('only on origin\n');

    const notes = async () =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`).items
        .map((i) => i.text)
        .join('\n');
    const end = Date.now() + 60_000;
    while (!(await notes()).includes('PR attached')) {
      if (Date.now() > end) throw new Error(`no PR:\n${await notes()}`);
      await new Promise((r) => setTimeout(r, 250));
    }
    const pointer = await git(w.remote, 'show', `captain/${task.id}:${task.id}.txt`);
    const oid = /oid sha256:(\w+)/.exec(pointer)?.[1] ?? pointer;
    expect([...lfs.files.keys()]).toContain(oid);
    // Git LFS's own hook did nothing that was not done.
    expect(await notes()).not.toContain('pre-push hook did not run');
  },
);
