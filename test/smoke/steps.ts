import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * One step of a critical user journey. `expect` is written for the verifier, who sees only this
 * text, the evidence and the screenshot: it says what a person would see if the step worked.
 */
export interface StepSpec {
  id: string;
  journey: string;
  title: string;
  expect: string;
  /** The step is about command output, not the page: no screenshot (it would repeat the last one). */
  textOnly?: boolean;
}

export type StepStatus = 'pass' | 'fail' | 'skip';

export interface StepResult extends StepSpec {
  status: StepStatus;
  /** Skipped on purpose: the feature has not landed yet. Does not make the run fail. */
  pending?: true;
  /** What the script's own assertion said when it failed. */
  error?: string;
  /** File name inside the report directory. */
  screenshot?: string;
  /** Command output or other text evidence, already trimmed. */
  evidence?: string;
  ms: number;
}

export interface StepContext {
  /** Attach text evidence (command output, an API answer) for the verifier. */
  note: (text: string) => void;
}

const MAX_EVIDENCE = 6000;

function trimEvidence(text: string): string {
  if (text.length <= MAX_EVIDENCE) return text;
  const half = MAX_EVIDENCE / 2;
  return `${text.slice(0, half)}\n… (${text.length - MAX_EVIDENCE} chars cut) …\n${text.slice(-half)}`;
}

/**
 * Runs steps in order and keeps what each one left behind. A failed step does not throw: later
 * steps that need it are skipped, so one bad step still yields a full report and screenshots.
 */
export class Recorder {
  readonly results: StepResult[] = [];
  /** Takes a screenshot (the desktop journey: the app's own window through its driver). */
  private shooter: ((path: string) => Promise<void>) | undefined;

  private readonly reportDir: string;
  private readonly log: (line: string) => void;

  constructor(reportDir: string, log: (line: string) => void) {
    this.reportDir = reportDir;
    this.log = log;
  }

  attachShooter(shooter: ((path: string) => Promise<void>) | undefined): void {
    this.shooter = shooter;
  }

  failed(): boolean {
    return this.results.some((r) => r.status === 'fail');
  }

  passed(id: string): boolean {
    return this.results.some((r) => r.id === id && r.status === 'pass');
  }

  skip(spec: StepSpec, why: string): void {
    this.results.push({ ...spec, status: 'skip', error: why, ms: 0 });
    this.log(`- ${spec.id} skipped: ${why}`);
  }

  /** A step planned for a feature that is not on main yet: listed as skipped, not a failure. */
  pending(spec: StepSpec, why: string): void {
    this.results.push({ ...spec, status: 'skip', pending: true, error: why, ms: 0 });
    this.log(`- ${spec.id} pending: ${why}`);
  }

  /** Run one step; `needs` lists step ids that must have passed first. */
  async step(
    spec: StepSpec,
    needs: readonly string[],
    body: (ctx: StepContext) => Promise<void>,
  ): Promise<boolean> {
    const missing = needs.filter((n) => !this.passed(n));
    if (missing.length > 0) {
      this.skip(spec, `needs ${missing.join(', ')}`);
      return false;
    }
    const notes: string[] = [];
    const started = Date.now();
    this.log(`▶ ${spec.id}: ${spec.title}`);
    let status: StepStatus = 'pass';
    let error: string | undefined;
    try {
      await body({ note: (t) => notes.push(t) });
    } catch (e) {
      status = 'fail';
      error = e instanceof Error ? e.message : String(e);
    }
    const shot = spec.textOnly === true ? undefined : await this.screenshot(spec.id);
    const result: StepResult = { ...spec, status, ms: Date.now() - started };
    if (error !== undefined) result.error = trimEvidence(error);
    if (shot !== undefined) result.screenshot = shot;
    // A failed command's output is evidence too; without it the verifier can only say unclear.
    if (error !== undefined) notes.push(`Output when the step stopped:\n${error}`);
    if (notes.length > 0) result.evidence = trimEvidence(notes.join('\n\n'));
    this.results.push(result);
    this.log(
      `${status === 'pass' ? '✓' : '✗'} ${spec.id} (${result.ms} ms)${error ? `: ${error}` : ''}`,
    );
    return status === 'pass';
  }

  private async screenshot(id: string): Promise<string | undefined> {
    if (this.shooter === undefined) return undefined;
    const file = `${String(this.results.length + 1).padStart(2, '0')}-${id}.png`;
    try {
      await this.shooter(join(this.reportDir, file));
      return file;
    } catch (e) {
      this.log(`  no screenshot of ${id}: ${e instanceof Error ? e.message : String(e)}`);
      return undefined;
    }
  }

  write(): void {
    writeFileSync(join(this.reportDir, 'steps.json'), JSON.stringify(this.results, null, 2));
  }
}
