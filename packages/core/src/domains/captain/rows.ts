import {
  CaptainMessageSchema,
  CheckpointSchema,
  type CaptainMessage,
  type Checkpoint,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { fromRow, insertRow, toColumns } from '../../sql.ts';

export const CAPTAIN_MESSAGE_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'run_id',
  'turn_id',
  'origin',
  'kind',
  'body',
  'ok',
  'created_at',
]);

export const CAPTAIN_MESSAGE_SELECT = `SELECT ${[...CAPTAIN_MESSAGE_COLUMNS].join(', ')} FROM captain_messages`;

export function captainMessageFromRow(row: unknown): CaptainMessage {
  const r = fromRow(row);
  // A nullable boolean: the shared bool mapping would turn NULL into false.
  return CaptainMessageSchema.parse({ ...r, ok: r['ok'] === null ? null : r['ok'] === 1 });
}

export function insertCaptainMessage(db: Db, m: CaptainMessage): void {
  insertRow(db, 'captain_messages', toColumns(m, CAPTAIN_MESSAGE_COLUMNS));
}

export const CHECKPOINT_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'created_at',
  'run_id',
  'note',
  'digest',
  'rotate',
]);

export const CHECKPOINT_SELECT = `SELECT ${[...CHECKPOINT_COLUMNS].join(', ')} FROM checkpoints`;

export function checkpointFromRow(row: unknown): Checkpoint {
  return CheckpointSchema.parse(fromRow(row));
}

export function insertCheckpoint(db: Db, c: Checkpoint): void {
  insertRow(db, 'checkpoints', toColumns(c, CHECKPOINT_COLUMNS));
}
