import { execFile } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { promisify } from 'node:util';
import type { StepResult } from './steps.ts';
import type { VerifyOutcome } from './verify.ts';

const run = promisify(execFile);
const REPO = 'cwan209/captain-ide';
const ISSUE_TITLE = 'Smoke test failing on the Mac mini';
const ISSUE_LABEL = 'smoke-test';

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

const gh = async (args: readonly string[]) =>
  (await run('gh', [...args], { timeout: 60_000 })).stdout;

/**
 * One open issue tracks a failing streak: the first failure opens it, later failures comment, the
 * first pass after them comments and closes it. Screenshots stay on the machine (path in the text).
 */
export async function reportIssue(r: {
  ok: boolean;
  reportDir: string;
  markdown: string;
}): Promise<void> {
  const open = (
    await gh([
      'issue',
      'list',
      '-R',
      REPO,
      '--label',
      ISSUE_LABEL,
      '--state',
      'open',
      '--json',
      'number',
      '--jq',
      '.[0].number // empty',
    ])
  ).trim();
  const body = `${r.markdown}\n\nScreenshots and logs on the Mac mini: \`${r.reportDir}\`\n`;
  if (r.ok) {
    if (open === '') return;
    await gh(['issue', 'comment', open, '-R', REPO, '--body', `Passing again.\n\n${body}`]);
    await gh(['issue', 'close', open, '-R', REPO]);
    return;
  }
  if (open !== '') {
    await gh(['issue', 'comment', open, '-R', REPO, '--body', body]);
    return;
  }
  await gh(['label', 'create', ISSUE_LABEL, '-R', REPO, '--color', 'B60205', '--force']);
  await gh([
    'issue',
    'create',
    '-R',
    REPO,
    '--title',
    ISSUE_TITLE,
    '--label',
    ISSUE_LABEL,
    '--body',
    body,
  ]);
}
