import { contextBridge, ipcRenderer, type IpcRendererEvent } from 'electron';
import {
  IPC,
  type CaptainBridge,
  type PageToPort,
  type PortToPage,
  type TerminalHandle,
} from '../shared/bridge.ts';

/**
 * Sandboxed preload (§9.2, §20.6): exposes a narrow, data-only bridge. No ipcRenderer, no Node,
 * no MessagePort reaches the page; terminal ports stay here and only bytes cross.
 */

const eventListeners = new Map<string, (event: unknown) => void>();
ipcRenderer.on(IPC.event, (_e, id: unknown, event: unknown) => {
  if (typeof id === 'string') eventListeners.get(id)?.(event);
});

const waitingPorts = new Map<string, (port: MessagePort) => void>();
const earlyPorts = new Map<string, MessagePort>();
ipcRenderer.on(IPC.terminalPort, (e: IpcRendererEvent, id: unknown) => {
  const port = e.ports[0];
  if (typeof id !== 'string' || port === undefined) return;
  const waiter = waitingPorts.get(id);
  if (waiter === undefined) earlyPorts.set(id, port);
  else {
    waitingPorts.delete(id);
    waiter(port);
  }
});

function portFor(id: string): Promise<MessagePort> {
  const early = earlyPorts.get(id);
  if (early !== undefined) {
    earlyPorts.delete(id);
    return Promise.resolve(early);
  }
  return new Promise((resolve) => waitingPorts.set(id, resolve));
}

const enc = new TextEncoder();

const bridge: CaptainBridge = {
  call: (method, params, opts) => ipcRenderer.invoke(IPC.call, method, params, opts),

  subscribe: async (topics, sinceSeq, onEvent) => {
    const id: unknown = await ipcRenderer.invoke(IPC.subscribe, topics, sinceSeq);
    if (typeof id !== 'string') throw new Error('subscribe refused');
    eventListeners.set(id, onEvent);
    return id;
  },

  unsubscribe: (id) => {
    eventListeners.delete(id);
    ipcRenderer.send(IPC.unsubscribe, id);
  },

  openTerminal: async (runId, cols, rows, handlers) => {
    const id: unknown = await ipcRenderer.invoke(IPC.terminalOpen, runId, cols, rows);
    if (typeof id !== 'string') throw new Error('terminal refused');
    const port = await portFor(id);
    port.onmessage = (m: MessageEvent<PortToPage>) => {
      const msg = m.data;
      switch (msg.type) {
        case 'snapshot':
          handlers.onSnapshot(msg.data);
          break;
        case 'output':
          handlers.onOutput(msg.data);
          break;
        case 'lagged':
          handlers.onLagged();
          break;
        case 'ended':
          handlers.onEnded({ state: msg.state, exitCode: msg.exitCode });
          break;
        case 'error':
          handlers.onEnded({ state: `error: ${msg.message}`, exitCode: null });
          break;
      }
    };
    port.start();
    const post = (msg: PageToPort) => {
      port.postMessage(msg);
    };
    const handle: TerminalHandle = {
      write: (data) => {
        post({ type: 'input', data: typeof data === 'string' ? enc.encode(data) : data });
      },
      resize: (c, r) => {
        post({ type: 'resize', cols: c, rows: r });
      },
      close: () => {
        post({ type: 'close' });
        port.close();
      },
    };
    return handle;
  },

  confirm: async (req) => (await ipcRenderer.invoke(IPC.confirm, req)) === true,

  onStatus: (listener) => {
    const on = (_e: IpcRendererEvent, s: Parameters<typeof listener>[0]) => {
      listener(s);
    };
    ipcRenderer.on(IPC.status, on);
    void ipcRenderer.invoke(IPC.statusNow).then((s: Parameters<typeof listener>[0] | null) => {
      if (s !== null) listener(s);
    });
    return () => ipcRenderer.removeListener(IPC.status, on);
  },
};

contextBridge.exposeInMainWorld('captainBridge', bridge);
