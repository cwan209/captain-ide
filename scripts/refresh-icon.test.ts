// refresh-icon.sh with stand-ins for the macOS programs it calls, so it runs on Linux too.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { afterEach, beforeEach, expect, test } from 'vitest';

const SCRIPT = join(import.meta.dirname, 'refresh-icon.sh');

let dir = '';
let app = '';
let index = '';
const killed = (): string =>
  existsSync(join(dir, 'killed')) ? readFileSync(join(dir, 'killed'), 'utf8') : '';

function icon(of: string, bytes: string): void {
  mkdirSync(join(of, 'Contents/Resources'), { recursive: true });
  writeFileSync(join(of, 'Contents/Resources/AppIcon.icns'), bytes);
}
const cksum = (bytes: string): string =>
  execFileSync('cksum', { input: bytes, encoding: 'utf8' }).trim();
function run(was: string, of = app): void {
  execFileSync('sh', [SCRIPT, was, of], {
    env: { ...process.env, PATH: `${join(dir, 'bin')}${delimiter}${process.env['PATH'] ?? ''}` },
  });
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'refresh-icon-'));
  app = join(dir, 'me/Applications/Quoll.app');
  index = join(dir, 'cache/com.apple.iconservices/store.index');
  mkdirSync(join(dir, 'bin'));
  mkdirSync(join(dir, 'cache/com.apple.iconservices'), { recursive: true });
  writeFileSync(index, 'old index');
  const programs = {
    id: 'echo me',
    dscl: `echo 'NFSHomeDirectory: ${dir}/me'`,
    getconf: `echo '${dir}/cache/'`,
    // As the real one when nothing of that name runs.
    killall: `echo "$*" >>'${dir}/killed'; exit 1`,
  };
  for (const [name, body] of Object.entries(programs))
    writeFileSync(join(dir, 'bin', name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  icon(app, 'quoll');
});
afterEach(() => {
  rmSync(dir, { recursive: true, force: true });
});

test('a changed icon gives the icon cache a new index', () => {
  run(cksum('wheel'));
  expect(existsSync(index)).toBe(false);
  expect(readFileSync(`${index}.quoll-old`, 'utf8')).toBe('old index');
  expect(killed()).toBe('-u me iconservicesagent\n-u me NotificationCenter\n');
});

test('the same icon and a first install leave the cache alone', () => {
  run(cksum('quoll'));
  run('');
  expect(existsSync(index)).toBe(true);
  expect(killed()).toBe('');
});

test('an app outside the person’s own Applications leaves the cache alone', () => {
  const other = join(dir, 'test-home/Applications/Quoll.app');
  icon(other, 'quoll');
  run(cksum('wheel'), other);
  expect(existsSync(index)).toBe(true);
  expect(killed()).toBe('');
});

test('no index and no icon are no error', () => {
  rmSync(index);
  run(cksum('wheel'));
  rmSync(join(app, 'Contents/Resources/AppIcon.icns'));
  run(cksum('wheel'));
  expect(killed()).toBe('');
});
