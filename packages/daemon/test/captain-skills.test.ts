import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, test } from 'vitest';
import { captainDrafts, draftsDir } from '../src/domains/captain/service.ts';
import {
  ensureTaskSizingSkill,
  TASK_SIZING_SKILL,
  taskSizingPointer,
} from '../src/domains/captain/skills.ts';

describe('task-sizing skill (Luke 12/16: a prompt he can edit, not code)', () => {
  test('written once with the default, never over the person’s own', async () => {
    const home = mkdtempSync(join(tmpdir(), 'cap-skill-'));
    const path = await ensureTaskSizingSkill(home);
    expect(readFileSync(path, 'utf8')).toBe(TASK_SIZING_SKILL);
    // #108: complex work may come as a few splits for the person to pick.
    expect(TASK_SIZING_SKILL).toContain('--option');
    // M4 acceptance 12/17: a root with no acceptance, findings listed to the person and left open.
    expect(TASK_SIZING_SKILL).toMatch(
      /top-level task[^.]*with acceptance criteria\nfor the whole result/,
    );
    expect(TASK_SIZING_SKILL).toMatch(/without asking them first: fix each one you\nagree with/);
    writeFileSync(path, 'mine');
    expect(await ensureTaskSizingSkill(home)).toBe(path);
    expect(readFileSync(path, 'utf8')).toBe('mine');
    expect(taskSizingPointer(path)).toContain(path);
  });
});

describe('captain drafts', () => {
  test('Captain may write only in its drafts directory', () => {
    const dir = draftsDir('/h/.captain');
    expect(dir).toBe('/h/.captain/captain/drafts');
    const p = captainDrafts(dir);
    expect(p.allowedTools).toContain('Write');
    expect(p.allowRules).toEqual(
      expect.arrayContaining(['Write(//h/.captain/captain/drafts/**)', 'Bash(capi:*)']),
    );
    expect(
      p.allowRules?.filter((r) => r.startsWith('Write(') || r.startsWith('Edit(')),
    ).toHaveLength(2);
  });
});
