import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import { xtermStyleAttr } from './dev/xtermStyleAttr.ts';
import { cspPreview } from './dev/cspPreview.ts';

// Dev server and preview of the mock build. The preview serves the same CSP as the shells, so e2e
// catches anything the strict policy would block in Electron.
export default defineConfig({
  plugins: [react(), cspPreview(), xtermStyleAttr()],
  // One local app, loaded from disk: chunk size doesn't cost a network round trip.
  build: { outDir: 'dist', emptyOutDir: true, sourcemap: true, chunkSizeWarningLimit: 1500 },
  server: { port: 5173, strictPort: true },
  preview: { port: 4173, strictPort: true },
});
