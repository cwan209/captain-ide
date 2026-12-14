import { mountApp } from '@captain/ui';
import type { CaptainBridge } from '../shared/bridge.ts';
import { createBridgeTransport } from './bridgeTransport.ts';

declare global {
  interface Window {
    captainBridge?: CaptainBridge;
  }
}

const root = document.getElementById('root');
const bridge = window.captainBridge;
if (root === null || bridge === undefined) {
  throw new Error('Captain must run inside its Electron shell (preload bridge missing)');
}
mountApp(root, createBridgeTransport(bridge));
