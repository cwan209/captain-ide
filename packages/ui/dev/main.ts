import { mountApp } from '../src/index.ts';
import { createMockTransport } from '../src/transport/mock/index.ts';

// Dev and e2e entry: the real UI against the in-memory mock daemon. `?latency=0` for fast tests.
const latency = Number(new URLSearchParams(window.location.search).get('latency') ?? '60');
const root = document.getElementById('root');
if (root === null) throw new Error('#root missing');
mountApp(root, createMockTransport({ latencyMs: Number.isFinite(latency) ? latency : 60 }));
