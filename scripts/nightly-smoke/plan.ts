// What .github/workflows/nightly-smoke.yml does with a night's result; tell.ts carries it out.

export interface Night {
  ok: boolean;
  /** The steps that did not pass, or why there is no result. */
  summary: string;
  report: string;
}

export interface OpenIssue {
  number: number;
  created_at: string;
}

export type Action =
  | { do: 'nothing' }
  | { do: 'open'; title: string; body: string }
  /** `title` undefined: leave it; `close`: the streak is over. */
  | { do: 'comment'; issue: number; title?: string; body: string; close: boolean };

const PERSON = 'cwan209';

/** The date where the Mac is: a night there starts on the day before in UTC. */
const day = (iso: string) =>
  new Intl.DateTimeFormat('en-CA', { timeZone: 'Australia/Melbourne' }).format(new Date(iso));

/** One open issue per red streak: its title says since when and what is red now. */
export function plan(night: Night, open: OpenIssue | undefined, now: string): Action {
  if (night.ok)
    return open === undefined
      ? { do: 'nothing' }
      : {
          do: 'comment',
          issue: open.number,
          body: `Passing again.\n\n${night.report}`,
          close: true,
        };
  const since = day(open?.created_at ?? now);
  const title = `Nightly smoke test red since ${since}: ${night.summary}`.slice(0, 200);
  const body = `@${PERSON} the smoke test of ${day(now)} is red: ${night.summary}\n\n${night.report}`;
  return open === undefined
    ? { do: 'open', title, body }
    : { do: 'comment', issue: open.number, title, body, close: false };
}

/** Longer than a late test or a late cron, shorter than the gap to the night before. */
const REPORT_WINDOW_MS = 12 * 3600_000;

/** For the cron: a red night when none of the `reports` (their times) is tonight's. */
export function missing(reports: readonly string[], now: string): Night | undefined {
  const since = Date.parse(now) - REPORT_WINDOW_MS;
  if (reports.some((at) => Date.parse(at) >= since)) return undefined;
  return {
    ok: false,
    summary: 'no result from the Mac mini',
    report:
      'The test did not start, stopped before its report, or could not reach GitHub. Log on the Mac mini: `~/.captain-smoke/logs/`.',
  };
}
