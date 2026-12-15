import { open } from 'node:fs/promises';

const DEFAULT_LIMIT = 256 * 1024;

export interface LogChunk {
  data: string;
  offset: number;
  nextOffset: number;
  size: number;
  eof: boolean;
}

/**
 * One byte range of a run's output.log (§5.3), base64 so split UTF-8 sequences and raw control
 * bytes survive the JSON wire. A missing log (cleaned up, never started) reads as empty.
 */
export async function readLogChunk(
  path: string,
  offset = 0,
  limit = DEFAULT_LIMIT,
): Promise<LogChunk> {
  let fh;
  try {
    fh = await open(path, 'r');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') {
      return { data: '', offset, nextOffset: offset, size: 0, eof: true };
    }
    throw err;
  }
  try {
    const { size } = await fh.stat();
    const start = Math.min(offset, size);
    const len = Math.min(limit, size - start);
    const buf = Buffer.alloc(len);
    const { bytesRead } = len === 0 ? { bytesRead: 0 } : await fh.read(buf, 0, len, start);
    const next = start + bytesRead;
    return {
      data: buf.subarray(0, bytesRead).toString('base64'),
      offset: start,
      nextOffset: next,
      size,
      eof: next >= size,
    };
  } finally {
    await fh.close();
  }
}
