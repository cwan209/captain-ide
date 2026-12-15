import { CaptainError, type ResultOf, type Source, type Watch } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
import {
  allSources,
  allWatches,
  itemStates,
  loadSource,
  loadWatch,
  type ItemState,
} from './rows.ts';

export function list(db: Db): ResultOf<'source.list'> {
  return { items: allSources(db) };
}

export function get(db: Db, ref: string): Source {
  return loadSource(db, ref);
}

export function items(db: Db, ref: string): Map<string, ItemState> {
  return itemStates(db, loadSource(db, ref).id);
}

export function item(db: Db, p: { source: string; key: string }): ResultOf<'source.item'> {
  const s = loadSource(db, p.source);
  const it = itemStates(db, s.id).get(p.key);
  if (it === undefined) throw new CaptainError('not_found', `${s.name} has no item ${p.key}`);
  return { source: s.name, key: p.key, polledAt: it.polledAt, snapshot: it.snapshot };
}

export function watches(db: Db, p: { taskId?: string | undefined }): { items: Watch[] } {
  return {
    items: allWatches(db, p.taskId === undefined ? undefined : resolveId(db, 'task', p.taskId)),
  };
}

export function watch(db: Db, ref: string): Watch {
  return loadWatch(db, resolveId(db, 'subscription', ref));
}
