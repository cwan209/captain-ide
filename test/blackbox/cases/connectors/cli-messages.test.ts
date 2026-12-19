// What a person reads from `capi connector …` and the dry runs of `source add` / `watch add`
// (v2 dogfood 12/19). The TS capi is frozen, so these pin the Rust one:
// - help and the --yes hint offer --dry-run only where the daemon can preview (#257);
// - a refused value says the rule in words and lists every allowed value (#258);
// - a dry run says it changed nothing, so its made-up id isn't taken for a real one (#259).
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'connector and source CLI text',
  () => {
    test('--dry-run is offered only where it works (#257)', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: 'off' } });
      for (const words of [
        ['connector', 'add'],
        ['connector', 'set'],
        ['connector', 'remove'],
      ]) {
        const help = await w.cap`${words[0]} ${words[1]} --help`;
        expect(help.stdout).toContain('no --dry-run');
      }
      expect((await w.cap`source add --help`).stdout).toContain('supports --dry-run');

      await w.capJson`connector add d2 https://mcp.example.com/mcp`;
      const remove = await w.cap`connector remove d2`;
      expect(remove.code).toBe(9);
      expect(remove.stderr).not.toContain('--dry-run');
      const dry = await w.cap`connector remove d2 --dry-run`;
      expect(dry.code).toBe(7);
      expect(dry.stderr).toContain('without --dry-run');
      expect(await w.capJson`connector list`).toMatchObject({ items: [{ name: 'd2' }] });
    });

    test('refused values say the rule in words (#258)', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: 'off' } });
      const url = await w.cap`connector add d1 http://127.0.0.1:9/mcp`;
      expect(url.code).toBe(7);
      expect(url.stderr).toContain('https://');
      expect(url.stderr).not.toContain('[^');
      const name = await w.cap`connector add ${'bad name!'} https://mcp.example.com/mcp`;
      expect(name.stderr).toContain('lowercase letter');
      const role = await w.cap`connector add d3 https://mcp.example.com/mcp --roles admin`;
      expect(role.stderr).toContain('captain, leader, worker, verifier');
      expect(role.stderr).not.toContain('other candidates');
      const help = await w.cap`connector add --help`;
      expect(help.stdout).toContain('https:// address');
    });

    test('a dry run says nothing was made (#259)', async () => {
      const w = await world({});
      const src = await w.cap`source add gh-x --kind github-pr --dry-run`;
      expect(src.code).toBe(0);
      expect(src.stderr).toContain('dry run: nothing was changed');
      expect(await w.capJson`source list`).toEqual({ items: [] });
      // --json stays one envelope on stdout for scripts.
      const json = await w.cap`source add gh-x --kind github-pr --dry-run --json`;
      expect(JSON.parse(json.stdout)).toMatchObject({ ok: true });
    });
  },
);
