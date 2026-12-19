import { mountApp } from '../src/index.ts';
import { adoptWsToken, createWebSocketTransport } from '../src/transport/websocket.ts';

// Browser shell entry (§9.4): served by the daemon, which fills in the build hash; the WebSocket
// goes back to the same origin with the session cookie and the token from the login redirect.
const root = document.getElementById('root');
if (root === null) throw new Error('#root missing');
const build =
  document.querySelector('meta[name="captain-build"]')?.getAttribute('content') ?? 'dev';
const readToken = () =>
  adoptWsToken(location, localStorage, (url) => {
    history.replaceState(null, '', url);
  });
if (readToken() === null) {
  // Fail closed, and say why: the cookie alone opens no socket.
  root.textContent = 'Not signed in. Run `capi open` in a terminal to get a login link.';
} else {
  mountApp(
    root,
    createWebSocketTransport({
      url: `ws://${location.host}/ws`,
      buildHash: build.startsWith('__') ? 'dev' : build,
      token: readToken,
    }),
  );
}
