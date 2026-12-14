import {
  CaptainError,
  canTransition,
  idMatches,
  isLive,
  type IdRef,
  type Run,
  type RunId,
  type RunState,
} from '@captain/protocol';

/**
 * What the runs domain needs from storage. Until core (line A) lands, MemoryRunStore stands in;
 * then a thin wrapper over core's run commands and queries replaces it. Every write goes through
 * this port, so that swap touches one file.
 */
export interface RunStore {
  create(run: Run): Run;
  get(id: RunId): Run | undefined;
  /** Full id or fragment (§ids): ambiguous → CaptainError('ambiguous_id'). */
  resolve(ref: IdRef): Run;
  list(filter?: { live?: boolean; states?: readonly RunState[] }): Run[];
  /** Applies a patch; a state change must be a legal transition (§6.1) or it is refused. */
  update(id: RunId, patch: Partial<Omit<Run, 'id'>>): Run;
}

export class MemoryRunStore implements RunStore {
  private readonly runs = new Map<RunId, Run>();

  create(run: Run): Run {
    if (this.runs.has(run.id)) throw new CaptainError('conflict', `run ${run.id} exists`);
    this.runs.set(run.id, run);
    return run;
  }

  get(id: RunId): Run | undefined {
    return this.runs.get(id);
  }

  resolve(ref: IdRef): Run {
    const hits = [...this.runs.values()].filter((r) => r.id === ref || idMatches(r.id, ref));
    const [first, second] = hits;
    if (first === undefined) throw new CaptainError('not_found', `no run matches ${ref}`);
    if (second !== undefined) {
      throw new CaptainError(
        'ambiguous_id',
        `${ref} matches ${hits.length} runs`,
        'use more digits',
        {
          matches: hits.map((r) => r.id),
        },
      );
    }
    return first;
  }

  list(filter: { live?: boolean; states?: readonly RunState[] } = {}): Run[] {
    return [...this.runs.values()]
      .filter((r) => filter.live !== true || isLive(r.state))
      .filter((r) => filter.states === undefined || filter.states.includes(r.state))
      .sort((a, b) => (a.id < b.id ? 1 : -1));
  }

  update(id: RunId, patch: Partial<Omit<Run, 'id'>>): Run {
    const run = this.runs.get(id);
    if (run === undefined) throw new CaptainError('not_found', `no run ${id}`);
    if (
      patch.state !== undefined &&
      patch.state !== run.state &&
      !canTransition(run.state, patch.state)
    ) {
      throw new CaptainError('conflict', `run ${id}: ${run.state} → ${patch.state} is not allowed`);
    }
    const next = { ...run, ...patch };
    this.runs.set(id, next);
    return next;
  }
}
