import {
  CaptainError,
  CaptainMessageSchema,
  CheckpointSchema,
  type CaptainMessage,
  type Checkpoint,
  type CaptainMessageKind,
  type Origin,
} from '@captain/protocol';
import { resolveId } from '../../sql.ts';
import { command } from '../../tx.ts';
import { loadRun } from '../runs/rows.ts';
import { insertCaptainMessage, insertCheckpoint } from './rows.ts';

export interface AddMessageParams {
  runId: string;
  turnId: string;
  origin: Origin;
  kind: CaptainMessageKind;
  body: string;
  ok?: boolean | null;
}

/** One dock row. Turn assembly (which turn a stream event belongs to) is the daemon's job. */
export const addMessage = command(
  'captain.addMessage',
  (tx, p: AddMessageParams): { message: CaptainMessage } => {
    const { db, ctx } = tx;
    const run = loadRun(db, resolveId(db, 'run', p.runId));
    if (run.role !== 'captain') {
      throw new CaptainError('validation', `run ${run.id} is not a Captain run`);
    }
    const message: CaptainMessage = {
      id: CaptainMessageSchema.shape.id.parse(tx.newId('captainMessage')),
      runId: run.id,
      turnId: p.turnId,
      origin: p.origin,
      kind: p.kind,
      body: p.body,
      ok: p.ok ?? null,
      createdAt: ctx.now,
    };
    insertCaptainMessage(db, message);
    tx.emit({
      type: 'captain.message_added',
      entity: 'captain',
      entityId: message.id,
      payload: { message },
    });
    return { message };
  },
);

export interface CheckpointParams {
  runId: string | null;
  note: string;
  digest: string;
  rotate: boolean;
}

/** One checkpoint (§11). The digest is built by the daemon; core only keeps it. */
export const checkpoint = command(
  'captain.checkpoint',
  (tx, p: CheckpointParams): { checkpoint: Checkpoint } => {
    const { db, ctx } = tx;
    const runId = p.runId === null ? null : loadRun(db, resolveId(db, 'run', p.runId)).id;
    const checkpoint = CheckpointSchema.parse({
      id: tx.newId('checkpoint'),
      createdAt: ctx.now,
      runId,
      note: p.note,
      digest: p.digest,
      rotate: p.rotate,
    });
    insertCheckpoint(db, checkpoint);
    tx.emit({
      type: 'captain.checkpointed',
      entity: 'captain',
      entityId: checkpoint.id,
      payload: { checkpoint },
    });
    return { checkpoint };
  },
);
