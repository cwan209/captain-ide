// Shell access to the §13 run slots (test/runs/runs.ts), for acceptance scripts that are not TS:
//
//   eval "$(node test/runs/cli.ts acquire --kind l1-r0 --pid $$ [--exclusive desktop])"
//   …  # uses $CAPTAIN_HOME, $CAPTAIN_WEB_PORT, $CAPTAIN_RUN_SLOT_ID, $CAPTAIN_RUN_REPORT_DIR
//   node test/runs/cli.ts release "$CAPTAIN_RUN_SLOT_ID"
//   node test/runs/cli.ts list
//   node test/runs/cli.ts gc          # clean up runs whose owner died
//
// `acquire` prints shell assignments; the slot is held for as long as --pid lives (the calling
// shell), so a crashed script frees it by itself. `release` stops the run's foreground daemon and
// removes the run's files (reports stay).
import { rmSync } from 'node:fs';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import {
  acquireRun,
  collectGarbage,
  defaultRoot,
  forgetTrust,
  launchdLabel,
  listRuns,
  type Exclusive,
  stopRunDaemon,
} from './runs.ts';
import { forgetTranscripts } from './transcripts.ts';

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    kind: { type: 'string', default: 'manual' },
    pid: { type: 'string' },
    root: { type: 'string', default: defaultRoot() },
    exclusive: { type: 'string', multiple: true },
  },
});
const [cmd, arg] = positionals;
const out = (s: string) => process.stdout.write(`${s}\n`);
const err = (s: string) => process.stderr.write(`${s}\n`);
const q = (s: string) => `'${s.replaceAll("'", "'\\''")}'`;

async function main(): Promise<number> {
  switch (cmd) {
    case 'acquire': {
      const exclusive = (values.exclusive ?? []).map((e): Exclusive => {
        if (e !== 'desktop' && e !== 'launchd') throw new Error(`--exclusive desktop|launchd`);
        return e;
      });
      const r = await acquireRun({
        kind: values.kind,
        root: values.root,
        exclusive,
        pid: values.pid === undefined ? process.ppid : Number(values.pid),
        log: err,
      });
      const vars = {
        ...r.env,
        CAPTAIN_RUN_SIDE: r.side,
        CAPTAIN_RUN_HOME: r.fakeHome,
        CAPTAIN_RUN_REPORT_DIR: r.reportDir,
        CAPTAIN_RUN_LABEL: r.label,
        CAPTAIN_RUN_CLAUDE_JSON: r.claudeJson,
      };
      for (const [k, v] of Object.entries(vars)) out(`export ${k}=${q(v)}`);
      // By reference, so the token never lands in a log or transcript that prints these lines.
      if (r.claudeTokenFile !== undefined)
        out(`export CLAUDE_CODE_OAUTH_TOKEN="$(cat ${q(r.claudeTokenFile)})"`);
      return 0;
    }
    case 'release': {
      if (arg === undefined || !/^[0-9a-z]{6}$/.test(arg)) throw new Error('release <run id>');
      const root = values.root;
      err(`runs: ${arg}: ${await stopRunDaemon(join(root, arg))}`);
      for (const l of listRuns(root))
        if (l.lock?.id === arg) rmSync(join(root, 'slots', `${l.slot}.lock`), { force: true });
      rmSync(join(root, arg), { recursive: true, force: true });
      rmSync(join(root, `${arg}.x`), { recursive: true, force: true });
      err(
        `runs: released ${arg} (launchd label ${launchdLabel(join(root, arg))} is the caller's to boot out)`,
      );
      err(`runs: ${forgetTrust(join(root, arg))}; ${forgetTrust(join(root, `${arg}.x`))}`);
      err(`runs: ${forgetTranscripts(join(root, arg))}`);
      return 0;
    }
    case 'list':
      for (const l of listRuns(values.root))
        out(
          `${l.slot.padEnd(8)} ${l.alive ? 'live ' : 'STALE'} ${l.lock?.id ?? '?'} ${l.lock?.kind ?? ''} port ${String(l.lock?.port ?? '-')} pid ${String(l.lock?.pid ?? '-')} since ${l.lock?.startedAt ?? '?'}`,
        );
      return 0;
    case 'gc':
      await collectGarbage(values.root, err);
      return 0;
    case undefined:
    default:
      err('usage: cli.ts acquire|release <id>|list|gc  (see the top of test/runs/cli.ts)');
      return 2;
  }
}

main().then(
  (c) => process.exit(c),
  (e: unknown) => {
    err(`runs: ${e instanceof Error ? e.message : String(e)}`);
    process.exit(1);
  },
);
