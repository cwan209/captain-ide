import { extname, resolve, sep } from 'node:path';

/** The page's origin. A custom scheme, not file://, so CSP and navigation checks have an origin. */
export const APP_SCHEME = 'app';
export const APP_HOST = 'captain';
export const APP_ORIGIN = `${APP_SCHEME}://${APP_HOST}`;

/**
 * BrowserWindow webPreferences (§20.6). Kept as a pure function so a test pins every flag: the
 * renderer shows untrusted agent output and PR text, and can act as the person, so one XSS must
 * not also reach Node.
 */
export function hardenedWebPreferences(preloadPath: string) {
  return {
    preload: preloadPath,
    contextIsolation: true,
    nodeIntegration: false,
    nodeIntegrationInWorker: false,
    nodeIntegrationInSubFrames: false,
    sandbox: true,
    webSecurity: true,
    allowRunningInsecureContent: false,
    webviewTag: false,
    navigateOnDragDrop: false,
    spellcheck: false,
    safeDialogs: true,
  } as const;
}

/** Only our own pages may be navigated to inside the window. */
export function isAppUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === `${APP_SCHEME}:` && u.host === APP_HOST;
  } catch {
    return false;
  }
}

/** Links that may be opened in the system browser, after a confirm: https only. */
export function isExternalOpenable(url: string): boolean {
  try {
    return new URL(url).protocol === 'https:';
  } catch {
    return false;
  }
}

const TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.map': 'application/json',
  '.json': 'application/json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
};

/**
 * Maps an app:// URL to a file under the renderer root, or null. Rejects anything that would leave
 * the root (`..`, encoded slashes) so the protocol can't serve arbitrary files.
 */
export function resolveAsset(
  root: string,
  url: string,
): { file: string; contentType: string } | null {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return null;
  }
  if (u.protocol !== `${APP_SCHEME}:` || u.host !== APP_HOST) return null;
  let path: string;
  try {
    path = decodeURIComponent(u.pathname);
  } catch {
    return null;
  }
  if (path.includes('\0') || path.includes('\\')) return null;
  const rel = path === '/' || path === '' ? 'index.html' : path.replace(/^\/+/, '');
  const base = resolve(root);
  const file = resolve(base, rel);
  if (file !== base && !file.startsWith(base + sep)) return null;
  const contentType = TYPES[extname(file)];
  if (contentType === undefined) return null;
  return { file, contentType };
}
