import './styles.css';
import type { Transport } from '@captain/protocol';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';
import { installStyleNonce } from './shared/terminal/styleNonce.ts';
import { TransportProvider } from './transport/context.tsx';

/**
 * Entry for every shell: Electron's renderer, the browser build and the dev server each make their
 * own Transport and hand it here. Nothing below knows which shell it runs in.
 */
export function mountApp(el: HTMLElement, transport: Transport): () => void {
  installStyleNonce(el.ownerDocument);
  const root = createRoot(el);
  root.render(
    <StrictMode>
      <TransportProvider transport={transport}>
        <App />
      </TransportProvider>
    </StrictMode>,
  );
  return () => {
    root.unmount();
  };
}
