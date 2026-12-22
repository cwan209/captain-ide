import { execFile } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { promisify } from 'node:util';
import type { StepResult } from './steps.ts';
import type { VerifyOutcome } from './verify.ts';

const run = promisify(execFile);
const REPO = 'cwan209/captain-ide';

const ICON = { pass: '✅', fail: '❌', skip: '⏭️', unclear: '❔' } as const;

export interface ReportInput {
  ok: boolean;
  mode: string;
  steps: readonly StepResult[];
  verdict: VerifyOutcome;
  disputed: readonly string[];
  cost: string;
  /** Wall time of the whole run and of the verifier alone. */
  totalMs: number;
  verifierMs: number;
}

const secs = (ms: number) => (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`);

/** report.md beside the screenshots: one table row per step, script and verifier side by side. */
export function renderReport(r: ReportInput): string {
  const rows = r.steps.map((s) => {
    const v = r.verdict.verdicts?.steps.find((x) => x.id === s.id);
    const vCell = v === undefined ? '—' : `${ICON[v.verdict]} ${v.reason}`;
    const why = s.error === undefined ? '' : ` — ${s.error.split('\n')[0] ?? ''}`;
    return `| ${s.journey} | ${s.id} | ${s.status === 'skip' ? '' : secs(s.ms)} | ${ICON[s.status]}${why.replaceAll('|', '\\|')} | ${vCell.replaceAll('|', '\\|')} | ${s.screenshot ?? ''} |`;
  });
  return [
    `# Captain smoke test: ${r.ok ? 'PASS' : 'FAIL'}`,
    '',
    `Installed from ${r.mode}. Verifier: ${
      r.verdict.verdicts === null
        ? `none (${r.verdict.error ?? 'unknown'})`
        : `${r.verdict.verdicts.summary}${r.verdict.costUsd === undefined ? '' : ` (verifier cost $${r.verdict.costUsd.toFixed(2)})`}`
    }`,
    '',
    '| Journey | Step | Time | Script | Independent verifier | Screenshot |',
    '| --- | --- | --- | --- | --- | --- |',
    ...rows,
    '',
    `Steps ${secs(r.steps.reduce((t, s) => t + s.ms, 0))} · verifier ${secs(r.verifierMs)} · whole run ${secs(r.totalMs)}`,
    '',
    ...(r.disputed.length === 0
      ? []
      : ['## Script and verifier disagree', '', ...r.disputed.map((d) => `- ${d}`), '']),
    ...r.steps
      .filter((s) => s.status === 'fail')
      .flatMap((s) => [`## ${s.id} failed`, '', '```', s.error ?? '', '```', '']),
    '## Captain at the end',
    '',
    '```',
    r.cost.trim(),
    '```',
    '',
  ].join('\n');
}

export function writeReport(dir: string, r: ReportInput): string {
  const md = renderReport(r);
  writeFileSync(join(dir, 'report.md'), md);
  writeFileSync(
    join(dir, 'report.json'),
    JSON.stringify(
      { ok: r.ok, mode: r.mode, steps: r.steps, verdict: r.verdict, disputed: r.disputed },
      null,
      2,
    ),
  );
  return md;
}

/** The steps that did not pass, or that only the verifier refused. */
export function redSteps(steps: readonly StepResult[]): string {
  const ids = (status: string) => steps.filter((s) => s.status === status).map((s) => s.id);
  const failed = ids('fail');
  const skipped = ids('skip').length;
  return (
    (failed.join(', ') || 'the verifier disagreed') +
    (skipped > 0 ? ` (${String(skipped)} steps not run)` : '')
  );
}

/** GitHub takes 65535 characters for all inputs, and as much for an issue. */
const MAX_REPORT = 50_000;

/**
 * Hand the result to .github/workflows/nightly-smoke.yml, which opens, updates or closes the
 * `smoke-test` issue. Not from here: an issue under the person's own login notifies nobody (#202).
 * Screenshots stay on the machine (path in the text).
 */
export async function sendResult(r: {
  ok: boolean;
  reportDir: string;
  markdown: string;
  summary: string;
}): Promise<void> {
  const file = join(r.reportDir, 'dispatch.json');
  const where = `Screenshots and logs on the Mac mini: \`${r.reportDir}\``;
  writeFileSync(
    file,
    JSON.stringify({
      ref: 'main',
      inputs: {
        ok: String(r.ok),
        summary: r.ok ? 'all passed' : r.summary,
        report: `${where}\n\n${r.markdown.slice(0, MAX_REPORT)}`,
      },
    }),
  );
  await run(
    'gh',
    [
      'api',
      '-X',
      'POST',
      `repos/${REPO}/actions/workflows/nightly-smoke.yml/dispatches`,
      '--input',
      file,
    ],
    { timeout: 60_000 },
  );
}
