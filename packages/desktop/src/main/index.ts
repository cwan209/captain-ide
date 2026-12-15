import { randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { CallOptionsSchema, METHODS, isMethodName, type ConfirmRequest } from '@captain/protocol';
import { contentSecurityPolicy, injectNonce } from '@captain/ui/csp';
import {
  BrowserWindow,
  MessageChannelMain,
  app,
  dialog,
  ipcMain,
  protocol,
  session,
  shell,
  type IpcMainEvent,
  type IpcMainInvokeEvent,
  type WebContents,
} from 'electron';
import { IPC, type PageToPort, type WireResult } from '../shared/bridge.ts';
import { ConfirmGate } from './confirmGate.ts';
import { DaemonClient } from './daemonClient.ts';
import { DaemonStarter, kickstartDaemon, kickstartHint } from './kickstart.ts';
import { captainHome, socketPath, userCredential } from './paths.ts';
import {
  APP_ORIGIN,
  APP_SCHEME,
  hardenedWebPreferences,
  isAppUrl,
  isExternalOpenable,
  resolveAsset,
} from './security.ts';
import { TerminalSession } from './terminalSession.ts';

// Injected by the bundler; 'dev' when run unbundled.
declare const __CAPTAIN_BUILD__: string | undefined;
const BUILD = typeof __CAPTAIN_BUILD__ === 'string' ? __CAPTAIN_BUILD__ : 'dev';

const home = captainHome();
const sock = socketPath(home);
const credential = () => userCredential(home);
const rendererRoot = join(__dirname, 'renderer');
const gate = new ConfirmGate();
const daemon = new DaemonClient({
  socketPath: sock,
  buildHash: BUILD,
  clientVersion: app.getVersion(),
  credential,
});

// Can't reach captaind → ask launchd to start it, then reconnect quickly (§7.1).
const starter = new DaemonStarter(() => kickstartDaemon({ home }));
daemon.onStatus((s) => {
  if (s.state !== 'disconnected') return;
  void starter.maybeStart().then((r) => {
    if (r === null) return;
    daemon.setHint(kickstartHint(r, home) ?? undefined);
    if (r.kind === 'started') daemon.retrySoon(1500);
  });
});

protocol.registerSchemesAsPrivileged([
  { scheme: APP_SCHEME, privileges: { standard: true, secure: true } },
]);

// Each Captain home gets its own Electron profile, so a dev build never shares cookies, storage or
// the single-instance lock with the real app.
if (process.env['CAPTAIN_HOME'] !== undefined) app.setPath('userData', join(home, 'electron'));

// One instance: a second window would race the first for take over and terminal sizes.
const primary = app.requestSingleInstanceLock();
if (!primary) app.quit();
app.on('second-instance', () => {
  const win = BrowserWindow.getAllWindows()[0];
  if (win === undefined) return;
  if (win.isMinimized()) win.restore();
  win.focus();
});

app.on('web-contents-created', (_e, contents) => {
  contents.on('will-attach-webview', (ev) => {
    ev.preventDefault();
  });
  contents.on('will-navigate', (ev, url) => {
    if (!isAppUrl(url)) ev.preventDefault();
  });
  contents.setWindowOpenHandler(({ url }) => {
    if (isExternalOpenable(url)) void openExternal(contents, url);
    return { action: 'deny' };
  });
});

async function openExternal(contents: WebContents, url: string) {
  const win = BrowserWindow.fromWebContents(contents);
  const options = {
    type: 'question' as const,
    buttons: ['Open in browser', 'Cancel'],
    defaultId: 1,
    cancelId: 1,
    message: 'Open this link in your browser?',
    detail: url,
  };
  const { response } =
    win === null ? await dialog.showMessageBox(options) : await dialog.showMessageBox(win, options);
  if (response === 0) await shell.openExternal(url);
}

/** IPC only from our own page, never from anything it may have navigated or framed. */
function trusted(e: IpcMainInvokeEvent | IpcMainEvent): boolean {
  const url = e.senderFrame?.url;
  return url !== undefined && isAppUrl(url);
}

const deny: WireResult = { ok: false, error: { code: 'forbidden', message: 'untrusted sender' } };

function registerIpc() {
  ipcMain.handle(IPC.call, async (e, method: unknown, params: unknown, rawOpts: unknown) => {
    if (!trusted(e)) return deny;
    if (typeof method !== 'string' || !isMethodName(method)) {
      return {
        ok: false,
        error: { code: 'not_found', message: `unknown method ${String(method)}` },
      };
    }
    const parsedOpts = CallOptionsSchema.safeParse(rawOpts ?? {});
    const opts = parsedOpts.success ? parsedOpts.data : {};
    // `confirmed` from the page is ignored; only a native-dialog grant sets it.
    const rest = { ...opts };
    delete rest.confirmed;
    const confirmed = METHODS[method].destructive === true && gate.consume(method);
    return daemon.call(method, params, confirmed ? { ...rest, confirmed: true } : rest);
  });

  let subSeq = 0;
  const subOwners = new Map<string, WebContents>();
  ipcMain.handle(IPC.subscribe, (e, topics: unknown, sinceSeq: unknown) => {
    if (!trusted(e)) return null;
    if (!Array.isArray(topics) || !topics.every((t) => typeof t === 'string')) return null;
    const id = `s${++subSeq}`;
    const sender = e.sender;
    subOwners.set(id, sender);
    daemon.subscribe(id, topics, typeof sinceSeq === 'number' ? sinceSeq : undefined, (event) => {
      if (!sender.isDestroyed()) sender.send(IPC.event, id, event);
    });
    sender.once('destroyed', () => {
      daemon.unsubscribe(id);
      subOwners.delete(id);
    });
    return id;
  });
  ipcMain.on(IPC.unsubscribe, (e, id: unknown) => {
    if (!trusted(e) || typeof id !== 'string' || subOwners.get(id) !== e.sender) return;
    daemon.unsubscribe(id);
    subOwners.delete(id);
  });

  let termSeq = 0;
  ipcMain.handle(IPC.terminalOpen, (e, runId: unknown, cols: unknown, rows: unknown) => {
    if (!trusted(e)) return null;
    if (typeof runId !== 'string' || typeof cols !== 'number' || typeof rows !== 'number') {
      return null;
    }
    const id = `t${++termSeq}`;
    const { port1, port2 } = new MessageChannelMain();
    const termSession = new TerminalSession({
      socketPath: sock,
      buildHash: BUILD,
      clientVersion: app.getVersion(),
      credential,
      runId,
      cols: clamp(cols),
      rows: clamp(rows),
      send: (msg) => {
        port1.postMessage(msg);
      },
    });
    port1.on('message', (m) => {
      termSession.fromPage(m.data as PageToPort);
    });
    port1.on('close', () => {
      termSession.close();
    });
    port1.start();
    e.sender.once('destroyed', () => {
      termSession.close();
    });
    e.sender.postMessage(IPC.terminalPort, id, [port2]);
    termSession.start();
    return id;
  });

  ipcMain.handle(IPC.confirm, async (e, req: unknown) => {
    if (!trusted(e)) return false;
    const r = parseConfirm(req);
    if (r === null) return false;
    const win = BrowserWindow.fromWebContents(e.sender);
    const def = r.method === undefined ? undefined : METHODS[r.method];
    const options = {
      type: 'warning' as const,
      buttons: [r.action, 'Cancel'],
      defaultId: 1,
      cancelId: 1,
      message: r.title,
      // The method line comes from main, not the page, so the person sees what will really run.
      detail: def === undefined ? r.body : `${r.body}\n\n${def.name}: ${def.summary}`,
      noLink: true,
    };
    const { response } =
      win === null
        ? await dialog.showMessageBox(options)
        : await dialog.showMessageBox(win, options);
    const ok = response === 0;
    if (ok && r.method !== undefined) gate.grant(r.method);
    return ok;
  });

  ipcMain.handle(IPC.statusNow, (e) => (trusted(e) ? daemon.status : null));
  daemon.onStatus((s) => {
    for (const w of BrowserWindow.getAllWindows()) w.webContents.send(IPC.status, s);
  });
}

function parseConfirm(req: unknown): ConfirmRequest | null {
  if (typeof req !== 'object' || req === null) return null;
  const { title, body, action, method } = req as Record<string, unknown>;
  if (typeof title !== 'string' || typeof body !== 'string' || typeof action !== 'string') {
    return null;
  }
  if (method !== undefined && (typeof method !== 'string' || !isMethodName(method))) return null;
  return {
    title: title.slice(0, 200),
    body: body.slice(0, 2000),
    action: action.slice(0, 60),
    ...(method === undefined ? {} : { method }),
  };
}

const clamp = (n: number) => Math.max(1, Math.min(1000, Math.floor(n)));

function serveApp() {
  protocol.handle(APP_SCHEME, async (request) => {
    const asset = resolveAsset(rendererRoot, request.url);
    if (asset === null) return new Response('not found', { status: 404 });
    try {
      const body = await readFile(asset.file);
      const nonce = randomBytes(18).toString('base64');
      const headers = {
        'Content-Type': asset.contentType,
        'Content-Security-Policy': contentSecurityPolicy(nonce),
        'X-Content-Type-Options': 'nosniff',
        'Cache-Control': 'no-store',
      };
      if (asset.contentType.startsWith('text/html')) {
        return new Response(injectNonce(body.toString('utf8'), nonce), { headers });
      }
      return new Response(body, { headers });
    } catch {
      return new Response('not found', { status: 404 });
    }
  });
}

function createWindow() {
  const win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 900,
    minHeight: 600,
    backgroundColor: '#0e1014',
    title: 'Captain',
    show: false,
    webPreferences: hardenedWebPreferences(join(__dirname, 'preload.cjs')),
  });
  win.once('ready-to-show', () => {
    win.show();
  });
  void win.loadURL(`${APP_ORIGIN}/`);
  return win;
}

void app.whenReady().then(() => {
  if (!primary) return;
  // The page needs no camera, notifications prompt, geolocation, etc.
  session.defaultSession.setPermissionRequestHandler((_wc, _perm, cb) => {
    cb(false);
  });
  session.defaultSession.setPermissionCheckHandler(() => false);
  serveApp();
  registerIpc();
  daemon.start();
  createWindow();
  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

// Agents live in the daemon (§3): closing the last window just closes the client.
app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') app.quit();
});
app.on('before-quit', () => {
  daemon.stop();
});
