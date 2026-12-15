import { readFile, writeFile } from 'node:fs/promises';
import type { CommandOutput, Core, Ctx } from '@captain/core';
import type { Source } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

/** PR kinds the global subscription turns into Needs-you items (§14.4, the old PR Watcher). */
export const GLOBAL_PR_KINDS = [
  'pr.ci_failed',
  'pr.changes_requested',
  'pr.approved',
  'pr.commented',
  'pr.conflict',
] as const;

/**
 * First start only: add `gh-mine` (every open PR of the gh user) and a global subscription that
 * puts its changes in Needs you. A marker file records that it ran, so a source the person
 * removed stays removed.
 */
export async function seedGithubWatch(
  core: Core,
  bus: Bus,
  log: Logger,
  markerPath: string,
): Promise<void> {
  const seeded = await readFile(markerPath, 'utf8').then(
    () => true,
    () => false,
  );
  if (seeded) return;
  const ctx: Ctx = { actor: 'system', now: new Date().toISOString() };
  try {
    const existing = core.query.sources.list().items.find((s) => s.name === 'gh-mine');
    const source =
      existing ??
      emit(bus, core.cmd.sources.add(ctx, { name: 'gh-mine', kind: 'github-pr', config: {} }))
        .source;
    emit(
      bus,
      core.cmd.sources.addWatch(ctx, {
        source: source.name,
        match: {
          kind: { in: [...GLOBAL_PR_KINDS] },
          // The person's own comments (and their agents', which use the same gh login) aren't news.
          any: [{ 'data.self': { exists: false } }, { 'data.self': { eq: false } }],
        },
        actions: [{ do: 'ask_user' }],
        until: 'forever',
      }),
    );
    await writeFile(markerPath, `${ctx.now}\n`, { mode: 0o600 });
    log.info('added gh-mine and the global PR subscription');
  } catch (err) {
    log.error('could not add the default GitHub source', errorFields(err));
  }
}

function emit<R>(bus: Bus, out: CommandOutput<R>): R {
  if (out.events.length > 0) bus.emit('core.events', out.events);
  return out.result;
}

/** The ask raised once when a source starts failing every poll (§14.3). */
export function brokenSourceAsk(source: Source, error: string): string {
  return [
    `Source ${source.name} keeps failing to poll: ${error}`,
    `Captain retries with backoff (at most hourly). After fixing it (for github-pr usually \`gh auth status\`), \`capi source poll ${source.name}\` checks now; \`capi source set ${source.name} --no-enabled\` silences it.`,
  ].join('\n');
}
