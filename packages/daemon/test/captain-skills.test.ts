import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, test } from 'vitest';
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
    writeFileSync(path, 'mine');
    expect(await ensureTaskSizingSkill(home)).toBe(path);
    expect(readFileSync(path, 'utf8')).toBe('mine');
    expect(taskSizingPointer(path)).toContain(path);
  });
});
