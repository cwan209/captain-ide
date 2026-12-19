import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import { xtermStyleAttr } from './dev/xtermStyleAttr.ts';

// Browser shell build (§9.4): the daemon serves dist-web/ with the shared CSP (protocol/csp.ts).
export default defineConfig({
  root: 'web',
  base: '/',
  plugins: [react(), xtermStyleAttr()],
  build: { outDir: '../dist-web', emptyOutDir: true, sourcemap: true, chunkSizeWarningLimit: 1500 },
});
