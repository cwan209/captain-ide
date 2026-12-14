import {
  CaptainError,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  type Topic,
} from '@captain/protocol';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTransport } from '../transport/context.tsx';

export interface QueryState<T> {
  data: T | undefined;
  error: CaptainError | undefined;
  /** True until the first answer for the current params; refetches keep showing the old data. */
  loading: boolean;
  refetch: () => void;
}

interface Answer<T> {
  key: string;
  data: T | undefined;
  error: CaptainError | undefined;
}

/** Coalesce bursts of events (one command emits several) into one refetch. */
const REFETCH_DEBOUNCE_MS = 40;

/**
 * Read through a method and re-read whenever an event arrives on `topics`. v0 refetches instead of
 * applying events incrementally: simple, and the daemon stays the only source of truth (§4.7).
 * `params: null` skips the call (e.g. while an id is unknown).
 */
export function useQuery<M extends MethodName>(
  method: M,
  params: ParamsOf<M> | null,
  topics: readonly Topic[],
): QueryState<ResultOf<M>> {
  const transport = useTransport();
  const [answer, setAnswer] = useState<Answer<ResultOf<M>> | null>(null);
  const key = params === null ? null : JSON.stringify(params);
  const topicKey = topics.join(',');
  const generation = useRef(0);

  const run = useCallback(() => {
    if (key === null) return;
    // Re-read params from the key so the callback only changes when their content does.
    const p = JSON.parse(key) as ParamsOf<M>;
    const mine = ++generation.current;
    transport.call(method, p).then(
      (result) => {
        if (mine === generation.current) setAnswer({ key, data: result, error: undefined });
      },
      (err: unknown) => {
        if (mine !== generation.current) return;
        setAnswer((prev) => ({
          key,
          data: prev?.key === key ? prev.data : undefined,
          error: toCaptainError(err),
        }));
      },
    );
  }, [transport, method, key]);

  useEffect(() => {
    if (key === null) return;
    run();
    if (topicKey === '') return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const sub = transport.subscribe(topicKey.split(','), () => {
      if (timer !== undefined) return;
      timer = setTimeout(() => {
        timer = undefined;
        run();
      }, REFETCH_DEBOUNCE_MS);
    });
    // After a reconnect the daemon state may have moved on without us.
    const offStatus = transport.onStatus((s) => {
      if (s.state === 'connected') run();
    });
    return () => {
      if (timer !== undefined) clearTimeout(timer);
      sub.close();
      offStatus();
    };
  }, [transport, run, key, topicKey]);

  // Never show the answer for other params (e.g. the previous task after navigating).
  const current = answer?.key === key ? answer : null;
  return {
    data: current?.data,
    error: current?.error,
    loading: key !== null && current === null,
    refetch: run,
  };
}

export function toCaptainError(err: unknown): CaptainError {
  if (err instanceof CaptainError) return err;
  const message = err instanceof Error ? err.message : String(err);
  return new CaptainError('internal', message);
}
