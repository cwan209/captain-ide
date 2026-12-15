import { readdir, readFile, unlink } from 'node:fs/promises';
import { join } from 'node:path';
import { RunIdSchema, TimestampSchema, type RunId } from '@captain/protocol';
import { z } from 'zod';
import type { Logger } from '../../log.ts';

/** One line of `<spool>/<runId>.jsonl`, written by `capi hook` while the daemon was unreachable. */
export const SpoolLineSchema = z.object({
  runId: RunIdSchema,
  event: z.string().min(1).max(64),
  payload: z.unknown(),
  at: TimestampSchema,
});
export type SpoolLine = z.infer<typeof SpoolLineSchema>;

/**
 * Replay spooled hook signals in time order, then delete the files (§7.2 step 4). A lost Stop would
 * leave drain waiting forever, so this runs before reconciliation and before anything else is served.
 */
export async function replaySpool(
  dir: string,
  ingest: (runId: RunId, event: string, payload: unknown, at: string) => void,
  log: Logger,
): Promise<number> {
  let files: string[];
  try {
    files = (await readdir(dir)).filter((f) => f.endsWith('.jsonl'));
  } catch {
    return 0;
  }
  const lines: SpoolLine[] = [];
  for (const f of files) {
    const text = await readFile(join(dir, f), 'utf8');
    for (const raw of text.split('\n')) {
      if (raw.trim() === '') continue;
      try {
        const parsed = SpoolLineSchema.safeParse(JSON.parse(raw));
        if (parsed.success) lines.push(parsed.data);
        else log.warn('bad spool line skipped', { file: f });
      } catch {
        // A hook killed mid-append leaves a torn last line.
        log.warn('torn spool line skipped', { file: f });
      }
    }
  }
  lines.sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0));
  for (const l of lines) ingest(l.runId, l.event, l.payload, l.at);
  for (const f of files) await unlink(join(dir, f)).catch(() => undefined);
  return lines.length;
}
