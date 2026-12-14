import { CaptainError, type MethodDef } from '@captain/protocol';
import type { Caller } from './identity.ts';

/**
 * Evaluates protocol's declarative rule for one call (§10.4). Scopes that need the task tree
 * (subtree, own_task, routed_to_me) or token grants are refused until core can answer them:
 * refusing is the safe direction while they can't be checked.
 */
export function authorize(caller: Caller, def: MethodDef, params: unknown): void {
  const scope = def.perm[caller.kind];
  if (scope === undefined) {
    throw new CaptainError('forbidden', `${caller.kind} may not call ${def.name}`);
  }
  switch (scope) {
    case 'any':
      return;
    case 'own_run': {
      if (caller.run === null)
        throw new CaptainError('forbidden', `${def.name} is for agent runs only`);
      const id =
        typeof params === 'object' && params !== null ? (params as { id?: unknown }).id : undefined;
      // Without an id the method acts on the caller's own run.
      if (id === undefined || id === caller.run.id) return;
      throw new CaptainError('forbidden', `${def.name}: a run may only act on itself`);
    }
    case 'subtree':
    case 'own_task':
    case 'routed_to_me':
    case 'token':
      throw new CaptainError(
        'forbidden',
        `${def.name}: scope '${scope}' for ${caller.kind} is not enforceable yet (needs the task store)`,
      );
  }
}
