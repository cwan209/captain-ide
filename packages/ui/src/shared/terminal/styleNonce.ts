/**
 * Stamps the page's CSP nonce on every <style> element created from now on. xterm.js builds its
 * own <style> elements at runtime; without a nonce a strict style-src blocks them (see csp.ts).
 * The nonce is per response and Chrome hides nonce attributes from CSS selectors, so this does not
 * reopen the door that 'unsafe-inline' would.
 */
export function installStyleNonce(doc: Document): void {
  const meta = doc.querySelector<HTMLMetaElement>('meta[name="csp-nonce"]');
  const nonce = meta?.content ?? '';
  // Dev servers and tests have no CSP; leave createElement alone there.
  if (nonce === '' || nonce.startsWith('__')) return;
  const original = doc.createElement.bind(doc);
  const patched = ((tagName: string, options?: ElementCreationOptions) => {
    const el = original(tagName, options);
    if (tagName.toLowerCase() === 'style') el.setAttribute('nonce', nonce);
    return el;
  }) as typeof doc.createElement;
  doc.createElement = patched;
}
