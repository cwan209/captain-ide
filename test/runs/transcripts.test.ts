import { mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, expect, test } from 'vitest';
import { forgetTranscripts } from './transcripts.ts';

let dir: string;
let projects: string;

beforeEach(() => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), 'transcripts-')));
  projects = join(dir, 'projects');
  mkdirSync(projects);
});
afterEach(() => {
  rmSync(dir, { recursive: true, force: true });
});

const named = (path: string) => path.replaceAll(/[^A-Za-z0-9]/g, '-');

test("removes a run's transcripts and nobody else's", () => {
  const root = join(dir, '.captain-runs');
  mkdirSync(root);
  const mine = ['abc123', 'abc123/worktrees/t_1', 'abc123.x/workspace'];
  const others = ['abc1234.x/workspace', 'zzz999.x/workspace', 'reports/abc123'];
  for (const p of [...mine, ...others]) mkdirSync(join(projects, named(join(root, p))));
  mkdirSync(join(projects, '-Users-me-repos-abc123'));

  expect(forgetTranscripts(join(root, 'abc123'), projects)).toContain('removed 3 ');
  expect(readdirSync(projects).sort()).toEqual(
    [...others.map((p) => named(join(root, p))), '-Users-me-repos-abc123'].sort(),
  );
});

test('finds transcripts recorded under the resolved path of a linked root', () => {
  const real = join(dir, 'real');
  mkdirSync(real);
  symlinkSync(real, join(dir, 'link'));
  mkdirSync(join(projects, named(join(real, 'abc123.x/workspace'))));

  forgetTranscripts(join(dir, 'link', 'abc123'), projects);
  expect(readdirSync(projects)).toEqual([]);
});

test('refuses a path that does not end in a run id', () => {
  mkdirSync(join(projects, '-Users-me-repos'));
  expect(() => forgetTranscripts('/Users/me', projects)).toThrow(/not a run's home/);
  expect(readdirSync(projects)).toEqual(['-Users-me-repos']);
});
