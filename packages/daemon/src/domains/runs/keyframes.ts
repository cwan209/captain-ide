import { appendFile, mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { z } from 'zod';
import { errorFields, type Logger } from '../../log.ts';
import type { ScreenAtOffset } from './screen.ts';

/**
 * Replay keyframes (§5.3): every few minutes a live run's headless screen is serialized next to its
 * log, at the exact log byte offset it stands for, so a replay seeks from the nearest one instead
 * of re-feeding the whole log. Layout: `<log without .log>.kf/` holding one `<offset>.ans` per
 * keyframe and `index.jsonl`, one line per keyframe, appended after its file is in place.
 */
export const KEYFRAME_INDEX = 'index.jsonl';

export const DEFAULT_KEYFRAME_EVERY_MS = 5 * 60_000;

const MetaSchema = z.object({
  offset: z.int().min(0),
  cols: z.int().positive(),
  rows: z.int().positive(),
  takenAt: z.string(),
  file: z.string().regex(/^\d+\.ans$/),
});
export type KeyframeMeta = z.infer<typeof MetaSchema>;

export interface Keyframe extends Omit<KeyframeMeta, 'file'> {
  /** Serialized screen (ANSI): written to a fresh terminal of cols × rows, it redraws the screen. */
  data: string;
}

/** `runs/<id>/output.log` → `runs/<id>/output.kf`. */
export function keyframeDirOf(logPath: string): string {
  return `${logPath.endsWith('.log') ? logPath.slice(0, -4) : logPath}.kf`;
}

/** Keyframes by offset, ascending. A torn last line (a crash mid-append) or junk is skipped. */
export async function listKeyframes(dir: string): Promise<KeyframeMeta[]> {
  let text: string;
  try {
    text = await readFile(join(dir, KEYFRAME_INDEX), 'utf8');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return [];
    throw err;
  }
  const byOffset = new Map<number, KeyframeMeta>();
  for (const line of text.split('\n')) {
    if (line.trim() === '') continue;
    let raw: unknown;
    try {
      raw = JSON.parse(line);
    } catch {
      continue;
    }
    const m = MetaSchema.safeParse(raw);
    if (m.success) byOffset.set(m.data.offset, m.data);
  }
  return [...byOffset.values()].sort((a, b) => a.offset - b.offset);
}

/** The keyframe nearest at or before byte `at`, or null when there is none (or its file is gone). */
export async function readKeyframe(dir: string, at: number): Promise<Keyframe | null> {
  const list = await listKeyframes(dir);
  let best: KeyframeMeta | undefined;
  for (const k of list) if (k.offset <= at) best = k;
  if (best === undefined) return null;
  try {
    const data = await readFile(join(dir, best.file), 'utf8');
    return { offset: best.offset, cols: best.cols, rows: best.rows, takenAt: best.takenAt, data };
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return null;
    throw err;
  }
}

/** Store one keyframe: data file first (via rename), then its index line. */
export async function writeKeyframe(
  dir: string,
  shot: ScreenAtOffset,
  takenAt: string,
): Promise<KeyframeMeta> {
  await mkdir(dir, { recursive: true, mode: 0o700 });
  const file = `${String(shot.offset).padStart(12, '0')}.ans`;
  const tmp = join(dir, `${file}.tmp`);
  await writeFile(tmp, shot.data, { mode: 0o600 });
  await rename(tmp, join(dir, file));
  const meta: KeyframeMeta = {
    offset: shot.offset,
    cols: shot.cols,
    rows: shot.rows,
    takenAt,
    file,
  };
  await appendFile(join(dir, KEYFRAME_INDEX), `${JSON.stringify(meta)}\n`, { mode: 0o600 });
  return meta;
}

export interface KeyframeRecorderOptions {
  dir: string;
  everyMs: number;
  /** The screen now, or null when it cannot be taken (mid escape sequence). */
  take: () => ScreenAtOffset | null;
  log: Logger;
  /** Offset already covered: the log's size when this screen started. */
  since?: number;
  now?: () => string;
}

/**
 * Takes a keyframe of one live run every `everyMs`, only when output arrived since the last one.
 * The serialize is synchronous (it must match the offset); the file writes are queued so ticks never
 * overlap, and a failure is logged and skipped: keyframes only speed replay up.
 */
export class KeyframeRecorder {
  private timer: NodeJS.Timeout | undefined;
  private last: number;
  private queue: Promise<void> = Promise.resolve();
  private readonly opts: KeyframeRecorderOptions;

  constructor(opts: KeyframeRecorderOptions) {
    this.opts = opts;
    this.last = opts.since ?? 0;
  }

  start(): void {
    if (this.timer !== undefined || !(this.opts.everyMs > 0)) return;
    this.timer = setInterval(() => {
      void this.tick();
    }, this.opts.everyMs);
    this.timer.unref();
  }

  /** Take one now if there is new output; resolves once it is stored (or skipped). */
  tick(): Promise<void> {
    let shot: ScreenAtOffset | null;
    try {
      shot = this.opts.take();
    } catch (err) {
      this.opts.log.warn('keyframe serialize failed', { dir: this.opts.dir, ...errorFields(err) });
      return this.queue;
    }
    if (shot === null || shot.offset <= this.last) return this.queue;
    this.last = shot.offset;
    const s = shot;
    const takenAt = (this.opts.now ?? (() => new Date().toISOString()))();
    this.queue = this.queue.then(async () => {
      try {
        await writeKeyframe(this.opts.dir, s, takenAt);
      } catch (err) {
        this.opts.log.warn('keyframe write failed', {
          dir: this.opts.dir,
          offset: s.offset,
          ...errorFields(err),
        });
      }
    });
    return this.queue;
  }

  /** Stop the timer; with `final`, one last keyframe so the end of a finished run seeks at once. */
  async stop(final: boolean): Promise<void> {
    if (this.timer !== undefined) clearInterval(this.timer);
    this.timer = undefined;
    if (final) await this.tick();
    await this.queue;
  }
}
