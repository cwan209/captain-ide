// §5.6 / §9.5 `capi wiki` for a person: a page reads as markdown with its links and a superseded
// banner, search hits as one line each, and `capi wiki edit <page>` alone opens $EDITOR and saves
// the next version (unchanged text saves nothing). Rust capi only.
import { chmodSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task, WikiPage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('capi wiki', () => {
  test('show, search, and edit in $EDITOR', async () => {
    const w = await world();
    const { task } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
    const { page: old } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'Cache plan'} --kind design --body ${'Use SQLite for the cache.'} --task-id ${task.id}`;
    const { page: v2 } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'Cache plan v2'} --kind design --body ${'Postgres views.'}`;
    await w.capJson`wiki supersede ${old.slug} --by ${v2.slug} --reason ${'load test'}`;

    const shown = (await w.cap`wiki show ${old.slug}`).stdout;
    expect(shown).toMatch(/^# Cache plan\n/);
    expect(shown).toContain(`SUPERSEDED by ${v2.id.slice(0, 2)}${v2.id.slice(-8)}: load test`);
    expect(shown).toContain(`made from t_${task.id.slice(-8)} Cache layer`);
    expect(shown).toContain('Use SQLite for the cache.');
    const hits = (await w.cap`wiki search ${'sqlite'}`).stdout;
    expect(hits).toContain('Cache plan (superseded)');
    expect(hits).toContain('[SQLite]');

    // An "editor" that appends a line, and one that changes nothing.
    const append = join(w.home, '..', 'append.sh');
    writeFileSync(append, '#!/bin/sh\nprintf "\\nMeasured: p99 4ms.\\n" >> "$1"\n');
    chmodSync(append, 0o755);
    const edited = await w.capArgv(['wiki', 'edit', v2.slug], { EDITOR: append });
    expect(edited.code, edited.stderr).toBe(0);
    const { page } = await w.capJson<{ page: WikiPage }>`wiki show ${v2.id}`;
    expect(page.version).toBe(2);
    expect(page.body).toBe('Postgres views.\nMeasured: p99 4ms.\n');
    const same = await w.capArgv(['wiki', 'edit', v2.slug], { EDITOR: 'true' });
    expect([same.code, same.stderr]).toEqual([0, 'no change; nothing saved\n']);
    expect((await w.capJson<{ page: WikiPage }>`wiki show ${v2.id}`).page.version).toBe(2);
  });

  test('what was written in the editor is still there when it could not be saved', async () => {
    const w = await world();
    const { page } = await w.capJson<{
      page: WikiPage;
    }>`wiki create ${'Notes'} --kind research --body ${'One line.'}`;
    const long = join(w.home, '..', 'long.sh');
    writeFileSync(
      long,
      '#!/bin/sh\nhead -c 200001 /dev/zero | tr "\\0" x >> "$1"\necho "the end" >> "$1"\n',
    );
    chmodSync(long, 0o755);
    const r = await w.capArgv(['wiki', 'edit', page.slug], { EDITOR: long });
    expect(r.code).toBe(7);
    const kept = /your text is in (\S+);/.exec(r.stderr)?.[1] ?? '';
    expect(r.stderr).toContain(`--body-file ${kept}`);
    expect(readFileSync(kept, 'utf8')).toMatch(/^One line\.x+the end\n$/);
    rmSync(kept);
  });
});
