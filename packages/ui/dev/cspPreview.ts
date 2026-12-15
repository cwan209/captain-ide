import type { Plugin } from 'vite';
import { contentSecurityPolicy, injectNonce } from '../src/csp.ts';

/**
 * The mock build is only ever served by `vite preview` for e2e, so a fixed nonce is fine here.
 * Real shells mint one per response. What matters is that the preview enforces the same policy.
 */
const E2E_NONCE = 'e2e-only-nonce-not-secret';

export function cspPreview(): Plugin[] {
  return [
    {
      name: 'captain-csp-nonce',
      apply: 'build',
      transformIndexHtml: (html) => injectNonce(html, E2E_NONCE),
    },
    {
      // Preview runs with command 'serve', so this half can't be build-only.
      name: 'captain-csp-header',
      configurePreviewServer(server) {
        server.middlewares.use((_req, res, next) => {
          res.setHeader('Content-Security-Policy', contentSecurityPolicy(E2E_NONCE));
          next();
        });
      },
    },
  ];
}
