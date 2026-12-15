import { createPublicKey, verify } from 'node:crypto';
import { existsSync, readFileSync, readlinkSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { CaptainError } from '@captain/protocol';
import { captainHome, type Env } from '../env.ts';

/** The command name on PATH. `cap` was the old one; uninstall and doctor still look for its shim. */
export const CLI_NAME = 'capi';
export const LEGACY_CLI_NAMES: readonly string[] = ['cap'];

export const REPO = 'cwan209/captain-ide';

/**
 * Release signing key (offline Ed25519, §7.8). Must equal PUBKEY in scripts/install.sh; a unit test
 * checks that. Changing it is a security-relevant change.
 */
export const RELEASE_PUBKEY = 'MCowBQYDK2VwAyEAJppXOyCRttCcuD5FHUOU2jbYEpNFksr2cMW1wBEEgNU=';

/** Where install.sh puts things (§7.8). Everything is under the home directory. */
export interface InstallLayout {
  home: string;
  daemonDir: string;
  /** `daemon/current`, a symlink to `daemon/<hash>`. */
  current: string;
  runtimeDir: string;
  binDir: string;
  /** The shim install.sh writes: ~/.local/bin/capi. */
  shim: string;
}

export function installLayout(env: Env): InstallLayout {
  const home = resolve(captainHome(env));
  const binDir = join(env['HOME'] ?? homedir(), '.local', 'bin');
  return {
    home,
    daemonDir: join(home, 'daemon'),
    current: join(home, 'daemon', 'current'),
    runtimeDir: join(home, 'runtime'),
    binDir,
    shim: join(binDir, CLI_NAME),
  };
}

/** The installed build, or null when this is a checkout (no `daemon/current`). */
export function installedBuild(l: InstallLayout): { dir: string; hash: string } | null {
  let target: string;
  try {
    target = readlinkSync(l.current);
  } catch {
    return null;
  }
  const dir = resolve(l.daemonDir, target);
  try {
    return { dir, hash: readFileSync(join(dir, 'BUILD_HASH'), 'utf8').trim() };
  } catch {
    return null;
  }
}

/**
 * A shim install.sh wrote, recognised by its content: it execs a `cap` inside some Captain home's
 * `daemon/current`. Anything else with the same name belongs to someone else and is left alone.
 */
export function isOurShim(path: string): boolean {
  if (!existsSync(path)) return false;
  try {
    const text = readFileSync(path, 'utf8');
    return text.length < 4096 && /CAPTAIN_HOME=.*\/daemon\/current\/bin\/cap/.test(text);
  } catch {
    return false;
  }
}

/** Ed25519 over the tarball bytes; the signature file holds base64 (scripts/release/sign.ts). */
export function verifyTarball(tarball: Buffer, sigBase64: string, pubkeyBase64: string): boolean {
  try {
    const key = createPublicKey({
      key: Buffer.from(pubkeyBase64, 'base64'),
      format: 'der',
      type: 'spki',
    });
    return verify(null, tarball, key, Buffer.from(sigBase64.trim(), 'base64'));
  } catch {
    return false;
  }
}

/**
 * The key to check releases with. Black-box tests sign with a throwaway key and say so with the same
 * two variables install.sh honours; a real install never sets them.
 */
export function releasePubkey(env: Env): string {
  if (env['CAPTAIN_INSTALL_TEST'] === '1') {
    const k = env['CAPTAIN_INSTALL_TEST_PUBKEY'];
    if (k !== undefined && k !== '') return k;
  }
  return RELEASE_PUBKEY;
}

export function assetName(platform: string = process.platform, arch: string = process.arch) {
  return `captain-${platform}-${arch}.tar.gz`;
}

/**
 * self-update and uninstall change the person's install, so only the person runs them. They work
 * without the daemon, so the daemon's permission table (§10.4) cannot refuse them; refuse here when
 * the caller is an agent run. The sandbox (§22.2) is the real boundary; this keeps an agent from
 * doing it by accident.
 */
export function refuseForAgents(env: Env, command: string): void {
  if (env['CAPTAIN_RUN_ID'] !== undefined) {
    throw new CaptainError(
      'forbidden',
      `${CLI_NAME} ${command} is for the person, not for agent runs`,
      'ask the person to run it in their own terminal',
    );
  }
}
