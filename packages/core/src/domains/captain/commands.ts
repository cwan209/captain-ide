import {
  CaptainError,
  CaptainMessageSchema,
  type CaptainMessage,
  type CaptainMessageKind,
  type Origin,
} from '@captain/protocol';
import { resolveId } from '../../sql.ts';
import { command } from '../../tx.ts';
import { loadRun } from '../runs/rows.ts';
import { insertCaptainMessage } from './rows.ts';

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
