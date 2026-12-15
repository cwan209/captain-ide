// Install (§7.8, §17.2 "安装"): build the real tarball, sign it with a throwaway key, run the real
// install.sh into a temp HOME. Test mode swaps in this Node and the throwaway key; everything else
// (signature check, layout, `current` switch, capi shim) is the shipped path. launchd stays out.
import { execFileSync, spawnSync } from 'node:child_process';
import { generateKeyPairSync, sign } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { REPO_ROOT } from '../../harness.ts';

const INSTALL = join(REPO_ROOT, 'scripts', 'install.sh');
let dir = '';
let tarball = '';
let pubkey = '';

beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), 'cpt-install-'));
  execFileSync(process.execPath, [join(REPO_ROOT, 'scripts/release/build.ts'), '--out', dir], {
    stdio: 'pipe',
  });
  const built = readdirSync(dir).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error('build produced no tarball');
  tarball = join(dir, 'captain.tar.gz');
  copyFileSync(join(dir, built), tarball);
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  pubkey = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
  writeFileSync(`${tarball}.sig`, sign(null, readFileSync(tarball), privateKey).toString('base64'));
}, 120_000);

afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

function install(home: string, from: string) {
  return spawnSync('sh', [INSTALL, '--from', from, '--no-launchd'], {
    encoding: 'utf8',
    env: {
      PATH: process.env['PATH'] ?? '/usr/bin:/bin',
      HOME: home,
      CAPTAIN_INSTALL_TEST: '1',
      CAPTAIN_INSTALL_TEST_NODE: process.execPath,
      CAPTAIN_INSTALL_TEST_PUBKEY: pubkey,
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
      expect(existsSync(join(current, 'captaind.mjs'))).toBe(true);

      const cap = spawnSync(join(home, '.local', 'bin', 'capi'), ['--help'], { encoding: 'utf8' });
      expect(cap.status).toBe(0);
      expect(cap.stdout).toMatch(/^capi: drive Captain/);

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

  test('a tampered tarball is refused before anything is unpacked', () => {
    const home = mkdtempSync(join(tmpdir(), 'cpt-home-'));
    try {
      const bad = join(dir, 'tampered.tar.gz');
      const bytes = readFileSync(tarball);
      bytes[Math.floor(bytes.length / 2)] = (bytes[Math.floor(bytes.length / 2)] ?? 0) ^ 1;
      writeFileSync(bad, bytes);
      copyFileSync(`${tarball}.sig`, `${bad}.sig`);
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
      writeFileSync(`${other}.sig`, sign(null, readFileSync(other), privateKey).toString('base64'));
      expect(install(home, other).stderr).toMatch(/signature check FAILED/);

      const unsigned = join(dir, 'unsigned.tar.gz');
      copyFileSync(tarball, unsigned);
      expect(install(home, unsigned).stderr).toMatch(/\.sig not found/);
    } finally {
      rmSync(home, { recursive: true, force: true });
    }
  });
});
