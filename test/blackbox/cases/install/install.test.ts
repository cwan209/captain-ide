// Install (§7.8, §17.2 "安装"): build the real tarball, sign it with a throwaway key, run the real
// install.sh into a temp HOME. Test mode swaps in the throwaway key;
// everything else (signature check, layout, `current` switch, capi shim) is the shipped path.
// launchd stays out.
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { generateKeyPairSync, type KeyObject, sign } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, test } from 'vitest';
import { sshsig } from '../../../../scripts/release/sshsig.ts';
import { closeAllWorlds, realDaemonAvailable, REPO_ROOT, world } from '../../harness.ts';

const INSTALL = join(REPO_ROOT, 'scripts/install.sh');

/** Both signature files a release carries: the raw `.sig` and v2's `.sshsig`. */
function signFile(file: string, key: KeyObject): void {
  const bytes = readFileSync(file);
  writeFileSync(`${file}.sig`, sign(null, bytes, key).toString('base64'));
  writeFileSync(`${file}.sshsig`, sshsig(key, bytes));
}
function copySigs(from: string, to: string): void {
  for (const ext of ['.sig', '.sshsig']) copyFileSync(`${from}${ext}`, `${to}${ext}`);
}
let dir = '';
let tarball = '';
let pubkey = '';
let releaseKey: KeyObject | undefined;
const signingKey = (): KeyObject => {
  if (releaseKey === undefined) throw new Error('beforeAll did not run');
  return releaseKey;
};

beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), 'cpt-install-'));
  execFileSync(
    process.execPath,
    [join(REPO_ROOT, 'scripts/release/build-rust.ts'), '--out', dir, '--no-ui', '--no-desktop'],
    { stdio: 'pipe' },
  );
  const built = readdirSync(dir).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error('build produced no tarball');
  tarball = join(dir, 'captain.tar.gz');
  copyFileSync(join(dir, built), tarball);
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  pubkey = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
  releaseKey = privateKey;
  signFile(tarball, privateKey);
  // A release build of the Rust workspace from scratch takes minutes.
}, 900_000);

afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

function install(
  home: string,
  from: string,
  env: Readonly<Record<string, string>> = {},
  cwd?: string,
) {
  return spawnSync('sh', [INSTALL, '--from', from, '--no-launchd'], {
    encoding: 'utf8',
    cwd,
    env: {
      PATH: process.env['PATH'] ?? '/usr/bin:/bin',
      HOME: home,
      CAPTAIN_INSTALL_TEST: '1',
      CAPTAIN_INSTALL_TEST_NODE: process.execPath,
      CAPTAIN_INSTALL_TEST_PUBKEY: pubkey,
      ...env,
    },
  });
}

describe('install.sh', () => {
  test('installs under the home directory; the capi shim runs; running it again is a repair', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const first = install(home, tarball);
      expect(first.stderr).toBe('');
      expect(first.status).toBe(0);
      expect(first.stdout).toMatch(/signature OK/);

      const current = join(home, '.captain', 'daemon', 'current');
      const target = readlinkSync(current);
      const hash = readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim();
      expect(target.endsWith(`/daemon/${hash}`)).toBe(true);
      expect(existsSync(join(current, 'bin/capi'))).toBe(true);

      for (const name of ['quoll', 'capi']) {
        const cap = spawnSync(join(home, '.local', 'bin', name), ['--help'], { encoding: 'utf8' });
        expect(cap.status).toBe(0);
        expect(cap.stdout).toMatch(/^capi: drive Quoll/);
      }

      // An install from before the rename left ~/.local/bin/cap; a repair removes ours, not others'.
      const bin = join(home, '.local', 'bin');
      const ours = readFileSync(join(bin, 'capi'), 'utf8');
      writeFileSync(join(bin, 'cap'), ours);
      const again = install(home, tarball);
      expect(again.status).toBe(0);
      expect(existsSync(join(bin, 'cap'))).toBe(false);
      writeFileSync(join(bin, 'cap'), '#!/bin/sh\necho someone else\n');
      expect(install(home, tarball).status).toBe(0);
      expect(existsSync(join(bin, 'cap'))).toBe(true);
      expect(readlinkSync(current)).toBe(target);
      // Leftover work directories would pile up in ~/.captain on every upgrade.
      expect(readdirSync(join(home, '.captain')).filter((f) => f.startsWith('.install'))).toEqual(
        [],
      );
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test("someone else's capi stays; a relative CAPTAIN_HOME works from everywhere", () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const bin = join(home, '.local', 'bin');
      mkdirSync(bin, { recursive: true });
      writeFileSync(join(bin, 'capi'), '#!/bin/sh\necho mine\n');
      const refused = install(home, tarball);
      expect(refused.status).toBe(1);
      expect(refused.stderr).toContain("is not Quoll's");
      expect(readFileSync(join(bin, 'capi'), 'utf8')).toContain('echo mine');
      expect(existsSync(join(home, '.captain'))).toBe(false);

      rmSync(join(bin, 'capi'));
      const relative = install(home, tarball, { CAPTAIN_HOME: 'data/captain' }, home);
      expect(relative.stderr).toBe('');
      const cap = spawnSync(join(bin, 'capi'), ['--help'], { cwd: '/', encoding: 'utf8' });
      expect(cap.status).toBe(0);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('a build older than the data is refused, and the installed one stays', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      const header = Buffer.alloc(4096);
      header.write('SQLite format 3\0', 'latin1');
      header.writeUInt32BE(70_000, 60);
      writeFileSync(join(home, '.captain', 'captain.db'), header);
      const current = join(home, '.captain', 'daemon', 'current');
      const live = readlinkSync(current);
      // The od of macOS ends with an empty line: every install over data was refused there.
      const od = join(home, 'bsd');
      mkdirSync(od);
      writeFileSync(join(od, 'od'), '#!/bin/sh\n/usr/bin/od "$@" && echo\n', { mode: 0o755 });
      const bsd = { PATH: `${od}:${process.env['PATH'] ?? ''}` };
      const r = install(home, tarball, bsd);
      expect(r.status).toBe(1);
      expect(r.stderr).toContain('older than your data');
      expect(r.stderr).toContain('(schema v70000, it');
      expect(readlinkSync(current)).toBe(live);
      expect(existsSync(join(live, 'bin', 'capi'))).toBe(true);

      header.writeUInt32BE(1, 60);
      writeFileSync(join(home, '.captain', 'captain.db'), header);
      for (const env of [{}, bsd]) {
        const again = install(home, tarball, env);
        expect(again.stderr).toBe('');
        expect(again.status).toBe(0);
      }
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('a home too long for agents is refused before anything is installed', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const long = join(home, 'h'.repeat(60));
      const r = install(home, tarball, { CAPTAIN_HOME: long });
      expect(r.status).toBe(1);
      expect(r.stderr).toContain('no agent can start');
      expect(existsSync(join(home, '.local', 'bin', 'capi'))).toBe(false);
      expect(existsSync(join(long, 'daemon'))).toBe(false);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('an install killed while it replaces the live build leaves a capi that runs', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      // The live build has just been moved aside: the worst moment.
      const shims = join(home, 'shims');
      mkdirSync(shims);
      writeFileSync(
        join(shims, 'mv'),
        '#!/bin/sh\n/bin/mv "$@"\ncase "$*" in */daemon/*.old) kill -9 $PPID ;; esac\n',
        { mode: 0o755 },
      );
      const path = `${shims}:${process.env['PATH'] ?? ''}`;
      expect(install(home, tarball, { PATH: path }).signal).toBe('SIGKILL');
      const capi = join(home, '.local', 'bin', 'capi');
      expect(spawnSync(capi, ['--version'], { encoding: 'utf8' }).stderr).toBe('');

      expect(install(home, tarball).status).toBe(0);
      const captain = join(home, '.captain');
      expect(readdirSync(captain).filter((f) => f.startsWith('.install'))).toEqual([]);
      expect(readdirSync(join(captain, 'daemon'))).toHaveLength(2);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('an install told to stop stops, and leaves nothing behind', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const shims = join(home, 'shims');
      mkdirSync(shims);
      writeFileSync(join(shims, 'tar'), '#!/bin/sh\nkill -TERM $PPID\n', { mode: 0o755 });
      const path = `${shims}:${process.env['PATH'] ?? ''}`;
      const r = install(home, tarball, { PATH: path });
      expect(r.stderr).toBe('capi: stopped, nothing was changed; run this again to finish\n');
      expect(r.status).toBe(143);
      expect(readdirSync(join(home, '.captain'))).toEqual([]);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('an install told to stop while it replaces the build finishes first', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const shims = join(home, 'shims');
      mkdirSync(shims);
      // `mv` runs only once the build is being put in place.
      const mv = '#!/bin/sh\nkill -INT $PPID\nkill -TERM $PPID\nexec /bin/mv "$@"\n';
      writeFileSync(join(shims, 'mv'), mv, { mode: 0o755 });
      const path = `${shims}:${process.env['PATH'] ?? ''}`;
      const r = install(home, tarball, { PATH: path });
      expect(r.status).toBe(0);
      expect(r.stdout).toContain('done');
      expect(readdirSync(join(home, '.captain', 'daemon'))).toHaveLength(2);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('a second install at the same time is refused by name', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    // Stands for the other install: a shell that is still running.
    const other = spawn('sh', ['-c', 'sleep 60; :'], { stdio: 'ignore' });
    try {
      mkdirSync(join(home, '.captain'));
      symlinkSync(String(other.pid), join(home, '.captain', '.install.lock'));
      const r = install(home, tarball);
      expect(r.status).toBe(1);
      expect(r.stderr).toContain('another install');
      expect(existsSync(join(home, '.captain', 'daemon'))).toBe(false);
    } finally {
      other.kill();
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('a tampered tarball is refused before anything is unpacked', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const bad = join(dir, 'tampered.tar.gz');
      const bytes = readFileSync(tarball);
      bytes[Math.floor(bytes.length / 2)] = (bytes[Math.floor(bytes.length / 2)] ?? 0) ^ 1;
      writeFileSync(bad, bytes);
      copySigs(tarball, bad);
      const r = install(home, bad);
      expect(r.status).not.toBe(0);
      expect(r.stderr).toMatch(/signature check FAILED/);
      expect(existsSync(join(home, '.captain', 'daemon'))).toBe(false);
      expect(existsSync(join(home, '.local', 'bin', 'capi'))).toBe(false);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });

  test('a tarball signed by another key is refused; a missing signature too', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const other = join(dir, 'other.tar.gz');
      copyFileSync(tarball, other);
      const { privateKey } = generateKeyPairSync('ed25519');
      signFile(other, privateKey);
      expect(install(home, other).stderr).toMatch(/signature check FAILED/);

      const unsigned = join(dir, 'unsigned.tar.gz');
      copyFileSync(tarball, unsigned);
      expect(install(home, unsigned).stderr).toMatch(/\.(ssh)?sig not found/);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });
});

/**
 * The built tarball again, as if from a later build: its BUILD_HASH and directory get a suffix.
 * `files` (VERSION, PLATFORM) are written into it before it is signed, as a release build does.
 */
function nextBuild(suffix: string, files: Record<string, string> = {}): string {
  const work = mkdtempSync(join(tmpdir(), 'cpt-next-'));
  try {
    execFileSync('tar', ['-xzf', tarball, '-C', work]);
    const [top] = readdirSync(work);
    if (top === undefined) throw new Error('empty tarball');
    const hash = readFileSync(join(work, top, 'BUILD_HASH'), 'utf8').trim();
    const name = top.replace(hash, `${hash}-${suffix}`);
    renameSync(join(work, top), join(work, name));
    writeFileSync(join(work, name, 'BUILD_HASH'), `${hash}-${suffix}\n`);
    for (const [file, text] of Object.entries(files)) writeFileSync(join(work, name, file), text);
    const out = join(dir, `next-${suffix}.tar.gz`);
    execFileSync('tar', ['-czf', out, name], { cwd: work });
    signFile(out, signingKey());
    return out;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

function capi(home: string, args: string[]) {
  return spawnSync(join(home, '.local', 'bin', 'capi'), args, {
    encoding: 'utf8',
    env: {
      PATH: `${join(home, '.local', 'bin')}:${process.env['PATH'] ?? '/usr/bin:/bin'}`,
      HOME: home,
      CAPTAIN_INSTALL_TEST: '1',
      CAPTAIN_INSTALL_TEST_NODE: process.execPath,
      CAPTAIN_INSTALL_TEST_PUBKEY: pubkey,
    },
  });
}

describe('capi self-update, doctor, uninstall on an installed build', () => {
  afterEach(closeAllWorlds);

  test('self-update installs a newer signed build, keeps the old one, refuses a tampered one', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      const current = join(home, '.captain', 'daemon', 'current');
      const before = readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim();

      const same = capi(home, ['self-update', '--from', tarball]);
      expect(same.stdout).toMatch(/already on build/);
      expect(same.status).toBe(0);

      const next = nextBuild('next');
      const up = capi(home, ['upgrade', '--from', next]);
      expect(up.stderr).toBe('');
      expect(up.status).toBe(0);
      expect(up.stdout).toMatch(/signature OK/);
      expect(readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim()).toBe(`${before}-next`);
      expect(existsSync(join(home, '.captain', 'daemon', before))).toBe(true);
      // The updated CLI runs.
      expect(capi(home, ['--help']).status).toBe(0);

      const bad = join(dir, 'bad.tar.gz');
      const bytes = readFileSync(nextBuild('bad'));
      bytes[bytes.length >> 1] = (bytes[bytes.length >> 1] ?? 0) ^ 1;
      writeFileSync(bad, bytes);
      copySigs(join(dir, 'next-bad.tar.gz'), bad);
      const refused = capi(home, ['self-update', '--from', bad]);
      expect(refused.status).not.toBe(0);
      expect(refused.stderr).toMatch(/signature check FAILED/);
      expect(readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim()).toBe(`${before}-next`);

      // A third build drops the oldest; current and the one before stay.
      expect(capi(home, ['self-update', '--from', nextBuild('third')]).status).toBe(0);
      expect(existsSync(join(home, '.captain', 'daemon', before))).toBe(false);
      expect(existsSync(join(home, '.captain', 'daemon', `${before}-next`))).toBe(true);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  }, 60_000);

  // Captain's session stays open all day: counted as a live run, it refused every upgrade (12/22).
  test.runIf(realDaemonAvailable())(
    'upgrade does not wait for Quoll sitting at its prompt',
    async () => {
      const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
      try {
        const w = await world({ agents: { captain: 'captain-asks' } });
        expect(install(home, tarball, { CAPTAIN_HOME: w.home }).status).toBe(0);
        await w.capJson`captain send ${'hello'}`;
        const state = async () =>
          (await w.capJson<{ run: { state: string } | null }>`captain status`).run?.state;
        await expect.poll(state, { timeout: 30_000 }).toBe('idle');
        // What the refusal used to count.
        expect((await w.capJson<{ liveRuns: number }>`status`).liveRuns).toBe(1);

        // The installed shim points at the world's home, so it asks the world's daemon.
        const up = capi(home, ['upgrade', '--from', nextBuild('idle'), '--dry-run']);
        expect(up.stderr).toBe('');
        expect(up.status).toBe(0);
        expect(up.stdout).toMatch(/dry run: would install .*-idle/);
      } finally {
        rmSync(home, { recursive: true, force: true });
      }
    },
    90_000,
  );

  // The signature covers the tarball only, so a replayed older signed release would pass it; the
  // VERSION inside the signed tarball is what self-update compares. v2 only (TS is frozen).
  test('self-update refuses an older signed release unless --allow-downgrade', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      const current = join(home, '.captain', 'daemon', 'current');
      const before = readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim();
      const hashNow = () => readFileSync(join(current, 'BUILD_HASH'), 'utf8').trim();

      // An install without VERSION (every one so far) compares with nothing.
      const v3 = capi(home, ['self-update', '--from', nextBuild('v3', { VERSION: 'v0.3.0\n' })]);
      expect(v3.stderr).toBe('');
      expect(v3.status).toBe(0);
      expect(hashNow()).toBe(`${before}-v3`);

      const older = nextBuild('v2', { VERSION: 'v0.2.0\n' });
      const refused = capi(home, ['self-update', '--from', older]);
      expect(refused.status).toBe(4);
      expect(refused.stderr).toMatch(/v0\.2\.0 is older than the installed v0\.3\.0/);
      expect(refused.stderr).toMatch(/--allow-downgrade/);
      expect(hashNow()).toBe(`${before}-v3`);

      // A build that says nothing about its version could be any older one.
      const bare = capi(home, ['self-update', '--from', nextBuild('bare')]);
      expect(bare.status).toBe(4);
      expect(hashNow()).toBe(`${before}-v3`);

      const plan9 = nextBuild('plan9', { VERSION: 'v0.4.0\n', PLATFORM: 'plan9-mips\n' });
      const wrong = capi(home, ['self-update', '--from', plan9, '--allow-downgrade']);
      expect(wrong.status).toBe(7);
      expect(wrong.stderr).toMatch(/plan9-mips/);
      expect(hashNow()).toBe(`${before}-v3`);

      const same = capi(home, [
        'self-update',
        '--from',
        nextBuild('again', { VERSION: 'v0.3.0\n' }),
      ]);
      expect(same.status).toBe(0);
      expect(same.stdout).toMatch(/already on v0\.3\.0/);
      expect(hashNow()).toBe(`${before}-v3`);

      const back = capi(home, ['self-update', '--from', older, '--allow-downgrade']);
      expect(back.stderr).toBe('');
      expect(back.status).toBe(0);
      expect(hashNow()).toBe(`${before}-v2`);
      expect(readFileSync(join(current, 'VERSION'), 'utf8').trim()).toBe('v0.2.0');
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  }, 60_000);

  test('doctor checks the installed build: native modules load and a pty opens', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      const r = capi(home, ['doctor', '--json']);
      const out = JSON.parse(r.stdout) as {
        data: { checks: { id: string; status: string; summary: string }[] };
      };
      const by = (id: string) => out.data.checks.find((c) => c.id === id);
      expect(by('install')?.status).toBe('ok');
      expect(by('pty')).toMatchObject({ status: 'ok' });
      expect(by('path')).toMatchObject({ status: 'ok' });
      // No daemon in this test: that is a failure, so the exit code says so.
      expect(by('daemon')?.status).toBe('fail');
      expect(r.status).toBe(1);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  }, 30_000);

  test('uninstall keeps the data directory; --purge removes it', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      expect(install(home, tarball).status).toBe(0);
      const data = join(home, '.captain');
      writeFileSync(join(data, 'captain.db'), '');

      const refused = capi(home, ['uninstall']);
      expect(refused.status).toBe(9);
      expect(existsSync(join(data, 'daemon'))).toBe(true);

      const r = capi(home, ['uninstall', '--yes']);
      expect(r.status).toBe(0);
      expect(existsSync(join(data, 'daemon'))).toBe(false);
      expect(existsSync(join(home, '.local', 'bin', 'capi'))).toBe(false);
      expect(existsSync(join(data, 'captain.db'))).toBe(true);

      expect(install(home, tarball).status).toBe(0);
      expect(capi(home, ['uninstall', '--purge', '--yes']).status).toBe(0);
      expect(existsSync(data)).toBe(false);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  }, 60_000);
});
