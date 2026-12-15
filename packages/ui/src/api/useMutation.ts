import {
  METHODS,
  type CaptainError,
  type CallOptions,
  type ConfirmRequest,
  type MethodName,
  type ParamsOf,
  type ResultOf,
} from '@captain/protocol';
import { useCallback, useState } from 'react';
import { useTransport } from '../transport/context.tsx';
import { toCaptainError } from './useQuery.ts';

export interface MutationState<M extends MethodName> {
  /** Resolves undefined when the person declined a confirmation or the call failed. */
  mutate: (params: ParamsOf<M>, confirm?: ConfirmRequest) => Promise<ResultOf<M> | undefined>;
  pending: boolean;
  error: CaptainError | undefined;
  reset: () => void;
}

/**
 * Call a mutating method. Destructive methods (`destructive: true` in the method table) need a
 * ConfirmRequest; the shell shows it outside the page's control (§20.6), and only then is the call
 * sent with `confirmed`.
 */
export function useMutation<M extends MethodName>(method: M): MutationState<M> {
  const transport = useTransport();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<CaptainError | undefined>(undefined);

  const mutate = useCallback(
    async (params: ParamsOf<M>, confirm?: ConfirmRequest) => {
      setError(undefined);
      let opts: CallOptions | undefined;
      if (METHODS[method].destructive === true) {
        if (confirm === undefined) throw new Error(`${method} is destructive: pass a confirmation`);
        const ok = await transport.confirm({ ...confirm, method, params });
        if (!ok) return undefined;
        opts = { confirmed: true };
      }
      setPending(true);
      try {
        return await transport.call(method, params, opts);
      } catch (err) {
        setError(toCaptainError(err));
        return undefined;
      } finally {
        setPending(false);
      }
    },
    [transport, method],
  );

  return {
    mutate,
    pending,
    error,
    reset: () => {
      setError(undefined);
    },
  };
}
