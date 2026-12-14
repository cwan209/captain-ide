import type { Transport } from '@captain/protocol';
import { createContext, useContext, type ReactNode } from 'react';

const TransportContext = createContext<Transport | null>(null);

export function TransportProvider(props: { transport: Transport; children: ReactNode }) {
  return <TransportContext value={props.transport}>{props.children}</TransportContext>;
}

/** The only way a component reaches the daemon. */
export function useTransport(): Transport {
  const t = useContext(TransportContext);
  if (t === null) throw new Error('useTransport outside TransportProvider');
  return t;
}
