import { describe, expect, test } from 'vitest';
import { ConfirmGate } from '../src/main/confirmGate.ts';
import {
  hardenedWebPreferences,
  isAppUrl,
  isExternalOpenable,
  resolveAsset,
} from '../src/main/security.ts';

test('webPreferences pin the §20.6 hardening', () => {
  expect(hardenedWebPreferences('/p.cjs')).toMatchObject({
    contextIsolation: true,
    nodeIntegration: false,
    nodeIntegrationInWorker: false,
    nodeIntegrationInSubFrames: false,
    sandbox: true,
    webSecurity: true,
    allowRunningInsecureContent: false,
    webviewTag: false,
  });
});

describe('navigation', () => {
  test('only app://captain is ours', () => {
    expect(isAppUrl('app://captain/#/task/t_1234')).toBe(true);
    expect(isAppUrl('app://evil/')).toBe(false);
    expect(isAppUrl('https://captain/')).toBe(false);
    expect(isAppUrl('file:///etc/passwd')).toBe(false);
  });

  test('only https opens externally', () => {
    expect(isExternalOpenable('https://github.com/x')).toBe(true);
    expect(isExternalOpenable('http://example.com')).toBe(false);
    expect(isExternalOpenable('file:///Applications/Calculator.app')).toBe(false);
    expect(isExternalOpenable('javascript:alert(1)')).toBe(false);
  });
});

describe('resolveAsset', () => {
  const root = '/opt/captain/renderer';
  test('maps the root to index.html and keeps files inside', () => {
    expect(resolveAsset(root, 'app://captain/')).toEqual({
      file: '/opt/captain/renderer/index.html',
      contentType: 'text/html; charset=utf-8',
    });
    expect(resolveAsset(root, 'app://captain/assets/index-1.js')?.file).toBe(
      '/opt/captain/renderer/assets/index-1.js',
    );
  });

  test('refuses traversal, other hosts and unknown types', () => {
    // URL parsing already collapses plain and %2e dot segments, so these stay under the root.
    expect(resolveAsset(root, 'app://captain/../../etc/passwd.html')?.file).toBe(
      '/opt/captain/renderer/etc/passwd.html',
    );
    expect(resolveAsset(root, 'app://captain/%2e%2e/%2e%2e/etc/x.js')?.file).toBe(
      '/opt/captain/renderer/etc/x.js',
    );
    // Encoded slashes survive URL parsing and would escape after decoding: refused.
    expect(resolveAsset(root, 'app://captain/..%2f..%2fx.js')).toBeNull();
    expect(resolveAsset(root, 'app://captain/a%5c..%5cb.js')).toBeNull();
    expect(resolveAsset(root, 'app://other/index.html')).toBeNull();
    expect(resolveAsset(root, 'app://captain/secret.key')).toBeNull();
  });
});

test('confirm grants are one-shot and expire', () => {
  let now = 0;
  const gate = new ConfirmGate(1000, () => now);
  expect(gate.consume('run.stop')).toBe(false);
  gate.grant('run.stop');
  expect(gate.consume('task.delete')).toBe(false);
  expect(gate.consume('run.stop')).toBe(true);
  expect(gate.consume('run.stop')).toBe(false);
  gate.grant('run.stop');
  now = 2000;
  expect(gate.consume('run.stop')).toBe(false);
});
