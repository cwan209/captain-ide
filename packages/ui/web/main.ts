import { mountApp } from '../src/index.ts';
import { createWebSocketTransport } from '../src/transport/websocket.ts';

// Browser shell entry (§9.4): served by the daemon, which fills in the build hash; the WebSocket
// goes back to the same origin, so the session cookie authenticates it.
const root = document.getElementById('root');
if (root === null) throw new Error('#root missing');
const build =
  document.querySelector('meta[name="captain-build"]')?.getAttribute('content') ?? 'dev';
mountApp(
  root,
  createWebSocketTransport({
    url: `ws://${location.host}/ws`,
    buildHash: build.startsWith('__') ? 'dev' : build,
  }),
);
