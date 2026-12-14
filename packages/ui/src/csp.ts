/**
 * The one Content-Security-Policy for every shell (Electron's app protocol, the daemon's web
 * server, the e2e preview server), so a page can't behave differently in one shell (§20.6).
 *
 * No 'unsafe-inline' and no 'unsafe-eval'. xterm.js writes its own <style> elements, so styles
 * carry a per-response nonce instead: the shell puts the same nonce in the header and in the page's
 * `csp-nonce` meta tag, and `installStyleNonce` stamps it on every <style> the page creates.
 */
export function contentSecurityPolicy(nonce: string): string {
  if (!/^[A-Za-z0-9+/=_-]{16,}$/.test(nonce)) throw new Error('CSP nonce must be 16+ base64 chars');
  return [
    "default-src 'none'",
    "script-src 'self'",
    `style-src 'self' 'nonce-${nonce}'`,
    "img-src 'self' data:",
    "font-src 'self' data:",
    "connect-src 'self'",
    "worker-src 'self'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
    "frame-src 'none'",
  ].join('; ');
}

/** Placeholder in index.html that a shell replaces with the response's nonce. */
export const CSP_NONCE_PLACEHOLDER = '__CAPTAIN_CSP_NONCE__';

/** Fills the nonce placeholder in an index.html. */
export function injectNonce(html: string, nonce: string): string {
  return html.replaceAll(CSP_NONCE_PLACEHOLDER, nonce);
}
