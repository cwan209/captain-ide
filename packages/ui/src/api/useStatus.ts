import type { TransportStatus } from '@captain/protocol';
import { useEffect, useState } from 'react';
import { useTransport } from '../transport/context.tsx';

export function useTransportStatus(): TransportStatus {
  const transport = useTransport();
  const [status, setStatus] = useState<TransportStatus>({ state: 'connecting' });
  useEffect(() => transport.onStatus(setStatus), [transport]);
  return status;
}
