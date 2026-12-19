// `capi panel wiki` (`^b w`, §9.5 Wiki row) in a real pty against a real daemon: the list with
// superseded pages greyed, `/` search in Chinese, a page with its banner and links, and `e` handing
// the terminal to $EDITOR and saving the next version.
import { chmodSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task, WikiPage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const ENTER = '\r';
const ESC = '\x1b';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust' || IMPL !== 'rust')(
  'v2 wiki window',
  { timeout: 60_000 },
  () => {
    test('list, search, read, edit in $EDITOR', async () => {
      const w = await world();
      const { task } = await w.capJson<{ task: Task }>`task new ${'缓存层'}`;
      const { page: old } = await w.capJson<{
        page: WikiPage;
      }>`wiki create ${'缓存方案'} --kind design --body ${'## 为什么\n\n我们决定用数据库做缓存。'} --task-id ${task.id}`;
      const { page: v2 } = await w.capJson<{
        page: WikiPage;
      }>`wiki create ${'缓存方案 v2'} --kind design --body ${'改用 Postgres。'}`;
      await w.capJson`wiki supersede ${old.id} --by ${v2.id} --reason ${'压测后换 Postgres'}`;

      const editor = join(w.home, '..', 'editor.sh');
      writeFileSync(editor, '#!/bin/sh\nprintf "\\n补充：p99 4ms\\n" >> "$1"\n');
      chmodSync(editor, 0o755);
      const page = ptyCapi(w, ['panel', 'wiki'], { cols: 100, rows: 30 }, { EDITOR: editor });
      await page.waitFor('Wiki (2)');
      expect(page.screen()).toContain('缓存方案（已取代）');

      page.write('/');
      page.write('缓存');
      page.write(ENTER);
      await page.waitFor('搜索「缓存」');
      page.write(ESC);
      await page.waitFor('Wiki (2)');

      // The list is newest change first: the superseded page was touched last.
      page.write(ENTER);
      await page.waitFor('压测后换 Postgres');
      const s = page.screen();
      expect(s).toContain('来自 任务');
      expect(s).toContain('缓存层');
      expect(s).toContain('我们决定用数据库做缓存。');
      page.write('q');
      await page.waitFor('Enter 看');

      page.write('e');
      await page.waitFor('已保存，第 3 版');
      const { page: saved } = await w.capJson<{ page: WikiPage }>`wiki show ${old.id}`;
      expect(saved.body).toContain('补充：p99 4ms');

      page.write('q');
      await page.exited;
    });
  },
);
