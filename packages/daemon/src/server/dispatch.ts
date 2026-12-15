import {
  CaptainError,
  METHODS,
  isMethodName,
  type CallOptions,
  type DaemonPhase,
  type ErrorBody,
  type MethodDef,
} from '@captain/protocol';
import { z } from 'zod';
import { errorFields, type Logger } from '../log.ts';
import type { Handler, Handlers } from './handlers.ts';
import type { Caller } from './identity.ts';
import { authorize, type ScopeLookup } from './permissions.ts';

/** While starting, hooks must still land (spool order) and clients may ask how far along we are (§7.2). */
const SERVED_WHILE_STARTING = new Set(['system.status', 'run.signal']);

const CORE_WRITES = /^(task|ask|source|watch)\./;

export type DispatchResult = { ok: true; result: unknown } | { ok: false; error: ErrorBody };

export interface Dispatcher {
  dispatch(
    caller: Caller,
    method: string,
    params: unknown,
    opts?: CallOptions,
    signal?: AbortSignal,
  ): Promise<DispatchResult>;
}

/**
 * decode → method lookup → phase gate → params → permission → handler → result check (§4.6).
 * Everything a handler returns is checked against the method's result schema, so a bug can't leak
 * fields (a run token, a pid) the protocol does not declare.
 */
export function createDispatcher(
  handlers: Handlers,
  phase: () => DaemonPhase,
  log: Logger,
  scope: ScopeLookup,
): Dispatcher {
  return {
    async dispatch(caller, method, params, opts = {}, signal) {
      try {
        if (!isMethodName(method)) {
          throw new CaptainError(
            'usage',
            `unknown method ${method}`,
            'capi schema lists the methods',
          );
        }
        const def: MethodDef = METHODS[method];
        if (phase() === 'starting' && !SERVED_WHILE_STARTING.has(method)) {
          throw new CaptainError(
            'daemon_unavailable',
            'daemon is starting',
            'retry in a few seconds',
          );
        }
        if (phase() === 'safe_mode' && method === 'run.start') {
          throw new CaptainError(
            'daemon_unavailable',
            'daemon is in safe mode after repeated crashes: it starts no runs',
            'read its log in ~/.captain/logs, then `capi daemon restart`',
          );
        }
        const parsed = def.params.safeParse(params ?? {});
        if (!parsed.success) {
          throw new CaptainError(
            'validation',
            `invalid params for ${method}`,
            undefined,
            z.treeifyError(parsed.error),
          );
        }
        authorize(caller, def, parsed.data, scope);
        // Only core commands can preview a write; run.* methods act on processes.
        if (opts.dryRun === true && def.mutates && !CORE_WRITES.test(method)) {
          throw new CaptainError('validation', `${method} has no dry run`);
        }
        if (
          def.destructive === true &&
          opts.confirmed !== true &&
          opts.dryRun !== true &&
          caller.kind === 'user'
        ) {
          throw new CaptainError('confirm_required', `${method} needs confirmation`, 'pass --yes');
        }
        const handler = handlers[method] as Handler<typeof method> | undefined;
        if (handler === undefined) {
          throw new CaptainError('internal', `${method} is not implemented yet`);
        }
        const result: unknown = await handler(parsed.data as never, {
          caller,
          opts,
          ...(signal === undefined ? {} : { signal }),
        });
        const checked = def.result.safeParse(result);
        if (!checked.success) {
          log.error('handler result does not match its schema', {
            method,
            issues: checked.error.issues,
          });
          throw new CaptainError('internal', `${method} produced an invalid result`);
        }
        return { ok: true, result: checked.data };
      } catch (err) {
        if (err instanceof CaptainError) return { ok: false, error: err.toBody() };
        log.error('handler failed', { method, ...errorFields(err) });
        return {
          ok: false,
          error: { code: 'internal', message: err instanceof Error ? err.message : String(err) },
        };
      }
    },
  };
}
