import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, readFile, readdir, readlink, rm, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { CaptainError, METHODS } from '@captain/protocol';
import { z } from 'zod';
import type { GlobalOpts } from '../args.ts';
import { connect } from '../client.ts';
import { buildHash, credential, socketPath } from '../env.ts';
import { labelFor, plistPath, probeDaemon } from './daemon.ts';
import type { LocalIo } from './io.ts';
import {
  assetName,
  CLI_NAME,
  installedBuild,
  installLayout,
  type InstallLayout,
  releasePubkey,
  REPO,
  refuseForAgents,
  verifyTarball,
} from './layout.ts';

const execFileAsync = promisify(execFile);

export const SELF_UPDATE_USAGE = `${CLI_NAME} self-update [--from <tarball>] [--version <tag>] [--force] [--dry-run]`;

interface Opts {
  from?: string;
  version?: string;
  force: boolean;
}

function parse(args: readonly string[]): Opts {
  const o: Opts = { force: false };
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    const val = (): string => {
      const v = args[i + 1];
      if (v === undefined) throw new CaptainError('usage', `${String(a)} needs a value`);
      i++;
      return v;
    };
    if (a === '--from') o.from = val();
    else if (a === '--version') o.version = val();
    else if (a === '--force') o.force = true;
    else throw new CaptainError('usage', `unknown option ${String(a)}`, SELF_UPDATE_USAGE);
  }
  return o;
}

const ReleaseSchema = z.object({
  tag_name: z.string(),
  draft: z.boolean(),
  prerelease: z.boolean(),
});

/** Newest stable release, else the newest prerelease; install.sh uses the same rule. */
export function pickRelease(list: readonly z.infer<typeof ReleaseSchema>[]): string | undefined {
  const published = list.filter((r) => !r.draft);
  return (published.find((r) => !r.prerelease) ?? published[0])?.tag_name;
}

/** GitHub's `releases/latest` skips prereleases, and every release so far is one, so list. */
async function latestTag(): Promise<string> {
  const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=20`, {
    headers: { accept: 'application/vnd.github+json' },
  });
  if (!res.ok) throw new Error(`GitHub answered ${String(res.status)} listing releases`);
  const list = z.array(ReleaseSchema).parse(await res.json());
  const tag = pickRelease(list);
  if (tag === undefined) throw new Error(`${REPO} has no releases`);
  return tag;
}

async function download(url: string): Promise<Buffer> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`download ${url}: HTTP ${String(res.status)}`);
  return Buffer.from(await res.arrayBuffer());
}

/**
 * `capi self-update` (§7.8 更新): get the release tarball, check its signature against the key built
 * into this CLI, then hand the checked tarball to the install.sh it carries, so an update and a
 * fresh install run the same steps (unpack, codesign, switch `current`, re-register launchd).
 *
 * Not yet the §7.6 drain: the daemon has no draining mode, so an update with live runs is refused
 * unless --force; the restarted daemon then recovers them the way it does after a crash (§7.5).
 */
export async function runSelfUpdate(
  args: readonly string[],
  io: LocalIo,
  globals: GlobalOpts,
): Promise<number> {
  refuseForAgents(io.env, 'self-update');
  const opts = parse(args);
  const layout = installLayout(io.env);
  const installed = installedBuild(layout);
  if (installed === null) {
    throw new CaptainError(
      'usage',
      `no installed Captain under ${layout.home} (this ${CLI_NAME} runs from a checkout)`,
      'in a checkout, update with git pull && pnpm install; install a release with install.sh',
    );
  }
  const say = (s: string) => {
    io.stdout(`${s}\n`);
  };

  await mkdir(layout.home, { recursive: true, mode: 0o700 });
  const work = join(layout.home, `.update.${String(process.pid)}`);
  await rm(work, { recursive: true, force: true });
  await mkdir(work, { recursive: true });
  try {
    const tarball = join(work, 'captain.tar.gz');
    let label: string;
    if (opts.from !== undefined) {
      const from = resolve(opts.from);
      if (!existsSync(`${from}.sig`)) {
        throw new CaptainError('usage', `${from}.sig not found: the signature must sit next to it`);
      }
      await writeFile(tarball, await readFile(from));
      await writeFile(`${tarball}.sig`, await readFile(`${from}.sig`));
      label = from;
    } else {
      const tag = opts.version ?? (await latestTag());
      const asset = assetName();
      const base = `https://github.com/${REPO}/releases/download/${tag}`;
      say(`downloading ${asset} from release ${tag}`);
      await writeFile(tarball, await download(`${base}/${asset}`));
      await writeFile(`${tarball}.sig`, await download(`${base}/${asset}.sig`));
      label = `${REPO}@${tag}`;
    }

    // Check before unpacking anything.
    const ok = verifyTarball(
      await readFile(tarball),
      await readFile(`${tarball}.sig`, 'utf8'),
      releasePubkey(io.env),
    );
    if (!ok) {
      throw new CaptainError(
        'validation',
        `signature check FAILED for ${label}: not installing it`,
        'the tarball was changed or signed with another key',
      );
    }
    say('signature OK');

    const unpack = join(work, 'unpack');
    await mkdir(unpack);
    await execFileAsync('tar', ['-xzf', tarball, '-C', unpack]);
    const [top] = (await readdir(unpack)).filter((n) => n.startsWith('captain-'));
    if (top === undefined) throw new CaptainError('validation', 'unexpected tarball layout');
    const newHash = (await readFile(join(unpack, top, 'BUILD_HASH'), 'utf8')).trim();
    const script = join(unpack, top, 'install.sh');
    if (!existsSync(script)) {
      throw new CaptainError(
        'validation',
        `build ${newHash} predates self-update (it carries no install.sh)`,
        `install it once with: sh install.sh --from <tarball>`,
      );
    }

    if (newHash === installed.hash && !opts.force) {
      say(`already on build ${newHash}`);
      return 0;
    }
    say(`build ${installed.hash} → ${newHash}`);

    const live = await liveRuns(io);
    if (live > 0 && !opts.force) {
      throw new CaptainError(
        'conflict',
        `${String(live)} run(s) are live; updating restarts the daemon and interrupts them`,
        'wait until they finish, or repeat with --force (they are resumed after the restart)',
      );
    }

    if (globals.dryRun) {
      say(`dry run: would install ${newHash} and restart the daemon`);
      return 0;
    }

    // Re-register launchd only where it is registered now; otherwise just switch the files.
    const launchd = process.platform === 'darwin' && existsSync(plistPath(labelFor(layout.home)));
    const r = await execFileAsync(
      'sh',
      [script, '--from', tarball, ...(launchd ? [] : ['--no-launchd'])],
      { env: { ...io.env, CAPTAIN_HOME: layout.home }, maxBuffer: 16 * 1024 * 1024 },
    ).catch((e: unknown) => {
      const err = e as { stdout?: string; stderr?: string; message: string };
      throw new CaptainError(
        'internal',
        `install.sh failed: ${(err.stderr ?? err.message).trim()}`,
        `the previous build is still in ${installed.dir}`,
      );
    });
    io.stdout(r.stdout);
    if (r.stderr) io.stderr(r.stderr);

    const removed = await prune(layout, installed.dir);
    if (removed.length > 0) say(`removed old builds: ${removed.join(', ')}`);
    say(`updated to ${newHash}; the previous build stays in ${installed.dir} for a rollback`);
    return 0;
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

async function liveRuns(io: LocalIo): Promise<number> {
  const sock = socketPath(io.env);
  if (!(await probeDaemon(sock))) return 0;
  const conn = await connect({
    socketPath: sock,
    buildHash: buildHash(io.env),
    clientVersion: buildHash(io.env),
    credential: credential(io.env, (p) => io.readFile(p)),
  });
  try {
    return METHODS['system.status'].result.parse(await conn.call('system.status', {}, {})).liveRuns;
  } finally {
    conn.close();
  }
}

/** Keep the build `current` points at and the one before it; drop older ones. */
export async function prune(layout: InstallLayout, previousDir: string): Promise<string[]> {
  const keep = new Set([resolve(previousDir)]);
  try {
    keep.add(resolve(layout.daemonDir, await readlink(layout.current)));
  } catch {
    return [];
  }
  const removed: string[] = [];
  for (const name of await readdir(layout.daemonDir)) {
    const dir = join(layout.daemonDir, name);
    if (name === 'current' || name.startsWith('current.') || keep.has(dir)) continue;
    if (!existsSync(join(dir, 'BUILD_HASH'))) continue;
    await rm(dir, { recursive: true, force: true });
    removed.push(name);
  }
  return removed;
}
