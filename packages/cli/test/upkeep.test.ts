import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, sign } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import type { DaemonStatus } from '@captain/protocol';
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest';
import type { GlobalOpts } from '../src/args.ts';
import { buildPlist, plistEnvValue, plistProgram } from '../src/local/daemon.ts';
import {
  claudeTrustFile,
  type DoctorDeps,
  type ExecResult,
  globalClaudeHooks,
  onPath,
  runChecks,
  runDoctor,
  spawnHelpers,
} from '../src/local/doctor.ts';
import type { LocalIo } from '../src/local/index.ts';
import {
  installedBuild,
  installLayout,
  isOurShim,
  RELEASE_PUBKEY,
  releasePubkey,
  verifyTarball,
} from '../src/local/layout.ts';
import { pickRelease, prune, runSelfUpdate } from '../src/local/self-update.ts';
import { planUninstall, removeTree, runUninstall } from '../src/local/uninstall.ts';

const REPO_ROOT = resolve(import.meta.dirname, '../../..');
const G = (o: Partial<GlobalOpts> = {}): GlobalOpts => ({
  json: false,
  help: false,
  dryRun: false,
  yes: false,
  ...o,
});

let dir = '';
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'cpt-upkeep-'));
});
afterEach(() => {
  vi.unstubAllEnvs();
  rmSync(dir, { recursive: true, force: true });
});

function io(env: Record<string, string>): LocalIo & { out: string; err: string } {
  const o = {
    env,
    out: '',
    err: '',
    stdout: (s: string) => {
      o.out += s;
    },
    stderr: (s: string) => {
      o.err += s;
    },
    readFile: (p: string) => readFileSync(p, 'utf8'),
    readStdin: () => '',
  };
  return o;
}

/** A fake install as install.sh lays it out: daemon/<hash>, current → it, ~/.local/bin/capi. */
function fakeInstall(home: string, hash: string): string {
  const cap = join(home, '.captain');
  const build = join(cap, 'daemon', hash);
  mkdirSync(join(build, 'bin'), { recursive: true });
  writeFileSync(join(build, 'BUILD_HASH'), `${hash}\n`);
  symlinkSync(build, join(cap, 'daemon', 'current'));
  mkdirSync(join(cap, 'runtime', 'node-v22'), { recursive: true });
  mkdirSync(join(home, '.local', 'bin'), { recursive: true });
  writeFileSync(
    join(home, '.local', 'bin', 'capi'),
    `#!/bin/sh\nCAPTAIN_HOME="${cap}" exec "${cap}/daemon/current/bin/cap" "$@"\n`,
    { mode: 0o755 },
  );
  return cap;
}

describe('release key and signatures', () => {
  test('the CLI checks releases with the same key install.sh pins', () => {
    const sh = readFileSync(join(REPO_ROOT, 'scripts', 'install.sh'), 'utf8');
    expect(sh).toContain(`PUBKEY="${RELEASE_PUBKEY}"`);
  });

  test('verifyTarball accepts the right key only; garbage signatures are false, not thrown', () => {
    const { privateKey, publicKey } = generateKeyPairSync('ed25519');
    const pub = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
    const data = Buffer.from('tarball bytes');
    const sig = sign(null, data, privateKey).toString('base64');
    expect(verifyTarball(data, sig, pub)).toBe(true);
    expect(verifyTarball(Buffer.from('tarball byteZ'), sig, pub)).toBe(false);
    expect(verifyTarball(data, sig, RELEASE_PUBKEY)).toBe(false);
    expect(verifyTarball(data, 'not base64 at all!', pub)).toBe(false);
  });

  test('the test key is honoured only in install test mode', () => {
    expect(releasePubkey({ CAPTAIN_INSTALL_TEST_PUBKEY: 'x' })).toBe(RELEASE_PUBKEY);
    expect(releasePubkey({ CAPTAIN_INSTALL_TEST: '1', CAPTAIN_INSTALL_TEST_PUBKEY: 'x' })).toBe(
      'x',
    );
  });
});

describe('install layout', () => {
  test('finds the installed build through current; a checkout has none', () => {
    const cap = fakeInstall(dir, 'abc123');
    const l = installLayout({ HOME: dir, CAPTAIN_HOME: cap });
    expect(l.shim).toBe(join(dir, '.local', 'bin', 'capi'));
    expect(installedBuild(l)).toEqual({ dir: join(cap, 'daemon', 'abc123'), hash: 'abc123' });
    expect(installedBuild(installLayout({ HOME: dir, CAPTAIN_HOME: join(dir, 'nope') }))).toBe(
      null,
    );
  });

  test('our shim is recognised by content; a same-named tool is not', () => {
    fakeInstall(dir, 'h');
    expect(isOurShim(join(dir, '.local', 'bin', 'capi'))).toBe(true);
    const other = join(dir, 'cap');
    writeFileSync(other, '#!/bin/sh\necho some other cap\n');
    expect(isOurShim(other)).toBe(false);
    expect(isOurShim(join(dir, 'missing'))).toBe(false);
  });

  test('prune keeps current and the previous build, removes older ones', async () => {
    const cap = fakeInstall(dir, 'new');
    for (const h of ['old1', 'prev']) {
      mkdirSync(join(cap, 'daemon', h));
      writeFileSync(join(cap, 'daemon', h, 'BUILD_HASH'), h);
    }
    mkdirSync(join(cap, 'daemon', 'not-a-build'));
    const l = installLayout({ HOME: dir, CAPTAIN_HOME: cap });
    expect(await prune(l, join(cap, 'daemon', 'prev'))).toEqual(['old1']);
  });
});

describe('capi self-update', () => {
  test('picks the newest stable release, else the newest prerelease; never a draft', () => {
    const r = (tag_name: string, prerelease: boolean, draft = false) => ({
      tag_name,
      prerelease,
      draft,
    });
    expect(pickRelease([r('v3', false, true), r('v2-pre', true), r('v1', false)])).toBe('v1');
    expect(pickRelease([r('v2-pre.2', true), r('v2-pre.1', true)])).toBe('v2-pre.2');
    expect(pickRelease([r('v9', false, true)])).toBeUndefined();
  });

  test('from a checkout it refuses and says how to update instead', async () => {
    const i = io({ HOME: dir, CAPTAIN_HOME: join(dir, '.captain') });
    await expect(runSelfUpdate([], i, G())).rejects.toThrow(/no installed Captain/);
  });

  test('a tampered tarball is refused and nothing changes', async () => {
    const cap = fakeInstall(dir, 'cur');
    const tar = join(dir, 'c.tar.gz');
    writeFileSync(tar, 'bytes');
    const { privateKey, publicKey } = generateKeyPairSync('ed25519');
    writeFileSync(`${tar}.sig`, sign(null, Buffer.from('other'), privateKey).toString('base64'));
    const i = io({
      HOME: dir,
      CAPTAIN_HOME: cap,
      CAPTAIN_INSTALL_TEST: '1',
      CAPTAIN_INSTALL_TEST_PUBKEY: publicKey
        .export({ type: 'spki', format: 'der' })
        .toString('base64'),
    });
    await expect(runSelfUpdate(['--from', tar], i, G())).rejects.toThrow(/signature check FAILED/);
    expect(installedBuild(installLayout(i.env))?.hash).toBe('cur');
  });

  /** A signed tarball whose install.sh only records how it was called. */
  function release(hash: string, withScript = true) {
    const { privateKey, publicKey } = generateKeyPairSync('ed25519');
    const src = join(dir, `src-${hash}`);
    const top = join(src, `captain-${hash}-linux-x64`);
    mkdirSync(top, { recursive: true });
    writeFileSync(join(top, 'BUILD_HASH'), `${hash}\n`);
    if (withScript) {
      writeFileSync(
        join(top, 'install.sh'),
        'echo "install.sh $*" > "$CAPTAIN_HOME/ran"\necho installed\n',
      );
    }
    const tar = join(dir, `${hash}.tar.gz`);
    execFileSync('tar', ['-czf', tar, '-C', src, `captain-${hash}-linux-x64`]);
    writeFileSync(`${tar}.sig`, sign(null, readFileSync(tar), privateKey).toString('base64'));
    const pub = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
    return { tar, pub };
  }

  test('a newer signed build runs its own install.sh; same build or --dry-run do nothing', async () => {
    // self-update looks for the LaunchAgent plist under os.homedir(); without this, a Mac with a
    // real Captain installed (~/Library/LaunchAgents/dev.captain.daemon.plist) drops --no-launchd (#156).
    vi.stubEnv('HOME', dir);
    const cap = fakeInstall(dir, 'cur');
    const env = (pub: string) => ({
      HOME: dir,
      CAPTAIN_HOME: cap,
      CAPTAIN_INSTALL_TEST: '1',
      CAPTAIN_INSTALL_TEST_PUBKEY: pub,
      PATH: process.env['PATH'] ?? '/usr/bin:/bin',
    });
    const same = release('cur');
    const i = io(env(same.pub));
    expect(await runSelfUpdate(['--from', same.tar], i, G())).toBe(0);
    expect(i.out).toMatch(/already on build cur/);

    const next = release('next');
    const d = io(env(next.pub));
    expect(await runSelfUpdate(['--from', next.tar], d, G({ dryRun: true }))).toBe(0);
    expect(d.out).toMatch(/dry run: would install next/);
    expect(existsSync(join(cap, 'ran'))).toBe(false);

    const u = io(env(next.pub));
    expect(await runSelfUpdate(['--from', next.tar], u, G())).toBe(0);
    expect(readFileSync(join(cap, 'ran'), 'utf8')).toMatch(
      /^install\.sh --from .*captain\.tar\.gz --no-launchd/,
    );
    expect(u.out).toMatch(/updated to next/);

    const old = release('old', false);
    await expect(runSelfUpdate(['--from', old.tar], io(env(old.pub)), G())).rejects.toThrow(
      /predates self-update/,
    );
  });

  test('a missing signature and unknown options are usage errors', async () => {
    const cap = fakeInstall(dir, 'cur');
    const i = io({ HOME: dir, CAPTAIN_HOME: cap });
    writeFileSync(join(dir, 'x.tar.gz'), '');
    await expect(runSelfUpdate(['--from', join(dir, 'x.tar.gz')], i, G())).rejects.toThrow(
      /\.sig not found/,
    );
    await expect(runSelfUpdate(['--bogus'], i, G())).rejects.toThrow(/unknown option/);
    await expect(runSelfUpdate(['--from'], i, G())).rejects.toThrow(/needs a value/);
  });
});

describe('agent runs', () => {
  test('cannot self-update or uninstall', async () => {
    const env = { HOME: dir, CAPTAIN_HOME: join(dir, '.captain'), CAPTAIN_RUN_ID: 'r' };
    await expect(runSelfUpdate([], io(env), G())).rejects.toThrow(/not for agent runs/);
    await expect(runUninstall([], io(env), G({ yes: true }))).rejects.toThrow(/not for agent runs/);
  });
});

describe('capi uninstall', () => {
  test('removeTree walks again when a dying daemon writes into the tree (ENOTEMPTY)', async () => {
    let calls = 0;
    const flaky = () => {
      calls++;
      if (calls < 3) return Promise.reject(Object.assign(new Error('busy'), { code: 'ENOTEMPTY' }));
      return Promise.resolve();
    };
    await removeTree('/x', flaky, 5);
    expect(calls).toBe(3);
    const denied = () => Promise.reject(Object.assign(new Error('no'), { code: 'EACCES' }));
    await expect(removeTree('/x', denied, 5)).rejects.toThrow('no');
  });

  test('keeps data and foreign files; --purge takes the data directory and warns of worktrees', () => {
    const cap = fakeInstall(dir, 'h');
    writeFileSync(join(dir, '.local', 'bin', 'cap'), '#!/bin/sh\necho not ours\n');
    mkdirSync(join(cap, 'worktrees', 't_1'), { recursive: true });
    const env = { HOME: dir, CAPTAIN_HOME: cap };
    const plan = planUninstall(env, false);
    expect(plan.remove).toEqual([
      join(dir, '.local', 'bin', 'capi'),
      join(cap, 'daemon'),
      join(cap, 'runtime'),
    ]);
    expect(plan.keep.join('\n')).toMatch(/not written by Captain/);
    expect(plan.keep.join('\n')).toMatch(/--purge removes/);
    const purge = planUninstall(env, true);
    expect(purge.remove).toEqual([join(dir, '.local', 'bin', 'capi'), cap]);
    expect(purge.worktrees).toEqual([join(cap, 'worktrees', 't_1')]);
  });

  test('without --yes it lists and refuses; --dry-run lists and exits 0', async () => {
    const cap = fakeInstall(dir, 'h');
    const i = io({ HOME: dir, CAPTAIN_HOME: cap });
    await expect(runUninstall([], i, G())).rejects.toThrow(/needs --yes/);
    expect(i.out).toMatch(/would remove .*daemon/);
    expect(await runUninstall(['--purge'], i, G({ dryRun: true }))).toBe(0);
    const j = io({ HOME: dir, CAPTAIN_HOME: cap });
    expect(await runUninstall([], j, G({ dryRun: true, json: true }))).toBe(0);
    expect(JSON.parse(j.out)).toMatchObject({ ok: true, data: { worktrees: [] } });
    await expect(runUninstall([], j, G({ json: true }))).rejects.toThrow(/needs --yes/);
    await expect(runUninstall(['--nope'], j, G())).rejects.toThrow(/unknown option/);
  });

  test.skipIf(process.platform === 'darwin')(
    '--yes removes builds and shim, keeps data',
    async () => {
      const cap = fakeInstall(dir, 'h');
      writeFileSync(join(cap, 'captain.db'), '');
      const i = io({ HOME: dir, CAPTAIN_HOME: cap });
      expect(await runUninstall([], i, G({ yes: true }))).toBe(0);
      expect(installedBuild(installLayout(i.env))).toBe(null);
      expect(readFileSync(join(cap, 'captain.db'), 'utf8')).toBe('');
      expect(isOurShim(join(dir, '.local', 'bin', 'capi'))).toBe(false);
    },
  );
});

describe('capi doctor', () => {
  const status: DaemonStatus = {
    protocol: '0',
    buildHash: 'h',
    daemonEpoch: 1,
    phase: 'ready',
    pid: 42,
    startedAt: '2026-12-15T00:00:00.000Z',
    liveRuns: 2,
  };
  const ok: ExecResult = { code: 0, stdout: 'v22\nSQLITE_OK\nPTY_OK\n', stderr: '' };

  /** An installed build with native modules laid out like the tarball's. */
  function installed(): { cap: string; helper: string; bin: string } {
    const cap = fakeInstall(dir, 'h');
    const build = join(cap, 'daemon', 'h');
    const helper = join(
      build,
      'node_modules',
      'node-pty',
      'prebuilds',
      'darwin-arm64',
      'spawn-helper',
    );
    mkdirSync(join(helper, '..'), { recursive: true });
    writeFileSync(helper, '', { mode: 0o644 });
    mkdirSync(join(build, 'node_modules', 'better-sqlite3', 'prebuilds'), { recursive: true });
    writeFileSync(join(build, 'node_modules', 'better-sqlite3', 'prebuilds', 'x.node'), '');
    return { cap, helper, bin: join(dir, '.local', 'bin') };
  }

  const deps = (env: Record<string, string>, over: Partial<DoctorDeps> = {}): DoctorDeps => ({
    env,
    platform: 'linux',
    here: dir,
    exec: () => Promise.resolve(ok),
    probe: () => Promise.resolve(true),
    status: () => Promise.resolve(status),
    ...over,
  });

  test('installed: flags the spawn-helper exec bit with its chmod, a PATH clash and the old shim', async () => {
    const { cap, helper, bin } = installed();
    const clash = join(dir, 'corp-bin');
    mkdirSync(clash);
    writeFileSync(join(clash, 'capi'), '#!/bin/sh\n', { mode: 0o755 });
    writeFileSync(
      join(bin, 'cap'),
      `#!/bin/sh\nCAPTAIN_HOME="${cap}" exec "${cap}/daemon/current/bin/cap" "$@"\n`,
      { mode: 0o755 },
    );
    const checks = await runChecks(
      deps({ HOME: dir, CAPTAIN_HOME: cap, PATH: `${clash}:${bin}`, CAPTAIN_BUILD_HASH: 'h' }),
    );
    const by = (id: string) => checks.find((c) => c.id === id);
    expect(by('install')).toMatchObject({ status: 'ok' });
    expect(by('spawn-helper')).toMatchObject({ status: 'fail', fix: `chmod 755 '${helper}'` });
    expect(by('path')).toMatchObject({ status: 'fail' });
    expect(by('path')?.summary).toContain(join(clash, 'capi'));
    expect(by('path-cap')).toMatchObject({ status: 'warn' });
    expect(by('daemon')).toMatchObject({ status: 'ok' });
    expect(by('pty')).toMatchObject({ status: 'ok' });
    expect(by('electron')).toBeUndefined();
    expect(by('claude')).toMatchObject({ status: 'fail' });

    chmodSync(helper, 0o755);
    const again = await runChecks(deps({ HOME: dir, CAPTAIN_HOME: cap, PATH: `${bin}:${clash}` }));
    expect(again.find((c) => c.id === 'spawn-helper')).toMatchObject({ status: 'ok' });
    expect(again.find((c) => c.id === 'path')).toMatchObject({ status: 'warn' });
  });

  test('daemon: down, safe mode, other build', async () => {
    const { cap } = installed();
    const env = { HOME: dir, CAPTAIN_HOME: cap, PATH: '' };
    const run = async (over: Partial<DoctorDeps>) =>
      (await runChecks(deps(env, over))).find((c) => c.id === 'daemon');
    expect(await run({ probe: () => Promise.resolve(false) })).toMatchObject({ status: 'fail' });
    expect(
      await run({ status: () => Promise.resolve({ ...status, phase: 'safe_mode' }) }),
    ).toMatchObject({ status: 'fail', summary: expect.stringMatching(/safe mode/) as unknown });
    expect(
      await run({ status: () => Promise.resolve({ ...status, buildHash: 'other' }) }),
    ).toMatchObject({ status: 'warn' });
    expect(await run({ status: () => Promise.reject(new Error('boom')) })).toMatchObject({
      status: 'warn',
    });
  });

  test('db-backup: age of the newest daily backup, warns when missing or stale', async () => {
    const { cap } = installed();
    const env = { HOME: dir, CAPTAIN_HOME: cap, PATH: '' };
    const now = Date.parse('2026-12-17T12:00:00Z');
    const list = (at: string | null, enabled = true) => ({
      dir: '/b',
      items:
        at === null
          ? []
          : [{ path: `/b/x.db`, kind: 'daily' as const, at, bytes: 1, schemaVersion: null }],
      auto: { enabled, keep: 7, intervalMinutes: 1440 },
    });
    const run = async (over: Partial<DoctorDeps>) =>
      (await runChecks(deps(env, { nowMs: () => now, ...over }))).find((c) => c.id === 'db-backup');
    expect(await run({})).toBeUndefined();
    expect(
      await run({ backups: () => Promise.reject(new Error('unknown method')) }),
    ).toBeUndefined();
    expect(
      await run({ backups: () => Promise.resolve(list('2026-12-17T02:00:00.000Z')) }),
    ).toMatchObject({ status: 'ok', summary: 'last DB backup 10h ago: /b/x.db' });
    expect(
      await run({ backups: () => Promise.resolve(list('2026-12-17T11:30:00.000Z', false)) }),
    ).toMatchObject({
      status: 'ok',
      summary: expect.stringMatching(/under an hour.*off/) as unknown,
    });
    expect(
      await run({ backups: () => Promise.resolve(list('2026-12-10T12:00:00.000Z')) }),
    ).toMatchObject({
      status: 'warn',
      summary: expect.stringMatching(/7d ago/) as unknown,
      fix: 'capi db backup',
    });
    expect(await run({ backups: () => Promise.resolve(list(null)) })).toMatchObject({
      status: 'warn',
      summary: 'no DB backup in /b yet',
    });
  });

  test('a pty that cannot open is a failure with the child output', async () => {
    const { cap } = installed();
    const checks = await runChecks(
      deps(
        { HOME: dir, CAPTAIN_HOME: cap, PATH: '' },
        {
          exec: () =>
            Promise.resolve({
              code: 1,
              stdout: '',
              stderr:
                'node:internal/x:1\n  throw err;\nError: posix_spawnp failed.\n    at x\n\nNode.js v22.22.0\n',
            }),
        },
      ),
    );
    expect(checks.find((c) => c.id === 'pty')?.summary).toMatch(/posix_spawnp failed/);
  });

  test('runDoctor prints marks and fixes, --json the list; exit 1 on a failure', async () => {
    const { cap } = installed();
    const env = { HOME: dir, CAPTAIN_HOME: cap, PATH: '' };
    const i = io(env);
    expect(await runDoctor([], i, G(), deps(env))).toBe(1);
    expect(i.out).toMatch(/✗ spawn-helper/);
    expect(i.out).toMatch(/fix: chmod 755/);
    const j = io(env);
    expect(await runDoctor([], j, G({ json: true }), deps(env))).toBe(1);
    expect(JSON.parse(j.out)).toMatchObject({ ok: true, data: { ok: false } });
    expect(await runDoctor(['extra'], j, G(), deps(env))).toBe(2);
  });

  test('a checkout: the real native modules load and open a pty here', async () => {
    const checks = await runChecks({
      ...deps({ HOME: dir, CAPTAIN_HOME: join(dir, '.captain'), PATH: process.env['PATH'] ?? '' }),
      here: import.meta.dirname,
      exec: (await import('../src/local/doctor.ts')).realExecForTests,
    });
    expect(checks.find((c) => c.id === 'install')?.summary).toMatch(/checkout/);
    expect(checks.find((c) => c.id === 'pty')).toMatchObject({ status: 'ok' });
    expect(checks.find((c) => c.id === 'electron')).toBeUndefined();
  }, 30_000);

  test('global Claude hooks are listed with their event and command', () => {
    const claude = join(dir, '.claude');
    mkdirSync(claude);
    writeFileSync(
      join(claude, 'settings.json'),
      JSON.stringify({
        hooks: {
          Stop: [{ hooks: [{ type: 'command', command: 'say done' }] }],
          PermissionRequest: [{ matcher: '*', hooks: [{ type: 'prompt' }] }],
        },
      }),
    );
    writeFileSync(join(claude, 'settings.local.json'), '{ not json');
    expect(globalClaudeHooks(claude)).toEqual([
      { file: join(claude, 'settings.json'), event: 'Stop', command: 'say done' },
      {
        file: join(claude, 'settings.json'),
        event: 'PermissionRequest',
        command: '(non-command hook)',
      },
    ]);
    expect(globalClaudeHooks(join(dir, 'none'))).toEqual([]);
  });

  test('claude.json trust file: missing, broken, odd shape, fine', () => {
    const f = join(dir, 'claude.json');
    expect(claudeTrustFile(f).status).toBe('ok');
    writeFileSync(f, '{ broken');
    expect(claudeTrustFile(f)).toMatchObject({
      status: 'warn',
      fix: expect.any(String) as unknown,
    });
    writeFileSync(f, JSON.stringify({ projects: [] }));
    expect(claudeTrustFile(f).status).toBe('warn');
    writeFileSync(f, JSON.stringify({ projects: {} }));
    expect(claudeTrustFile(f).status).toBe('ok');
  });

  test('onPath and spawnHelpers', () => {
    const a = join(dir, 'a');
    mkdirSync(a);
    writeFileSync(join(a, 'tool'), '', { mode: 0o755 });
    writeFileSync(join(a, 'noexec'), '', { mode: 0o644 });
    expect(onPath('tool', `${a}::${a}:/nope`)).toEqual([join(a, 'tool')]);
    expect(onPath('noexec', a)).toEqual([]);
    const pty = join(dir, 'pty');
    mkdirSync(join(pty, 'build', 'Release'), { recursive: true });
    writeFileSync(join(pty, 'build', 'Release', 'spawn-helper'), '');
    expect(spawnHelpers(pty)).toEqual([join(pty, 'build', 'Release', 'spawn-helper')]);
  });
});

describe('plist parsing', () => {
  test('reads back env values and the program buildPlist wrote', () => {
    const plist = buildPlist({
      label: 'l',
      nodePath: '/n/node',
      entry: '/e/captaind.mjs',
      home: '/h',
      logsDir: '/h/logs',
      path: '/usr/bin',
      extraEnv: { CAPTAIN_WORKSPACE: '/repo/a&b' },
    });
    expect(plistEnvValue(plist, 'CAPTAIN_WORKSPACE')).toBe('/repo/a&b');
    expect(plistEnvValue(plist, 'PATH')).toBe('/usr/bin');
    expect(plistEnvValue(plist, 'NOPE')).toBeUndefined();
    expect(plistProgram(plist)).toEqual(['/n/node', '/e/captaind.mjs', 'run']);
    expect(plistProgram('')).toEqual([]);
  });
});
