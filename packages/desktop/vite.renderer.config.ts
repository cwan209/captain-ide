import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

// Renderer bundle, served by main over app:// with the shared CSP (security.ts, ui/src/csp.ts).
export default defineConfig({
  root: 'renderer',
  base: './',
  plugins: [react()],
  build: {
    outDir: '../dist/renderer',
    emptyOutDir: true,
    sourcemap: true,
    chunkSizeWarningLimit: 1500,
  },
});
