// Run by .github/workflows/nightly-smoke.yml: turns the night's result (or its absence, on the cron)
// into the `smoke-test` issue. The rules are in plan.ts.
// No packages, so that the workflow has nothing to install.
import { missing, plan, type Night } from './plan.ts';

const env = (name: string): string => process.env[name] ?? '';
const LABEL = 'smoke-test';
const log = (line: string) => process.stdout.write(`${line}\n`);

async function api(method: string, path: string, body?: object): Promise<unknown> {
  const res = await fetch(`${env('GITHUB_API_URL')}/repos/${env('GITHUB_REPOSITORY')}/${path}`, {
    method,
    headers: { authorization: `Bearer ${env('GH_TOKEN')}`, accept: 'application/vnd.github+json' },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  if (!res.ok) throw new Error(`${method} ${path}: ${String(res.status)} ${await res.text()}`);
  return res.json();
}

const list = (o: unknown): unknown[] => (Array.isArray(o) ? (o as unknown[]) : []);
const field = (o: unknown, key: string): unknown =>
  typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;
const created = (o: unknown): string => {
  const at = field(o, 'created_at');
  if (typeof at !== 'string')
    throw new Error(`no created_at in ${JSON.stringify(o).slice(0, 200)}`);
  return at;
};

const now = new Date().toISOString();

async function tonight(): Promise<Night | undefined> {
  if (env('GITHUB_EVENT_NAME') !== 'schedule')
    return { ok: env('OK') === 'true', summary: env('SUMMARY'), report: env('REPORT') };
  const runs = await api(
    'GET',
    'actions/workflows/nightly-smoke.yml/runs?event=workflow_dispatch&per_page=10',
  );
  return missing(list(field(runs, 'workflow_runs')).map(created), now);
}

const night = await tonight();
if (night === undefined) {
  log('the Mac mini reported tonight');
} else {
  const [found] = list(await api('GET', `issues?labels=${LABEL}&state=open&per_page=1`));
  const open =
    found === undefined
      ? undefined
      : { number: Number(field(found, 'number')), created_at: created(found) };
  const action = plan(night, open, now);
  log(JSON.stringify({ ...action, body: undefined }));
  if (action.do === 'open') {
    await api('POST', 'issues', { title: action.title, body: action.body, labels: [LABEL] });
  } else if (action.do === 'comment') {
    await api('POST', `issues/${String(action.issue)}/comments`, { body: action.body });
    if (action.close) await api('PATCH', `issues/${String(action.issue)}`, { state: 'closed' });
    else await api('PATCH', `issues/${String(action.issue)}`, { title: action.title });
  }
}
