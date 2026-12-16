import { describe, expect, test } from 'vitest';
import { tuiConfig } from '../src/main.ts';
import { needsOsascript, notifySequence, osascriptArgs } from '../src/notify.ts';

describe('tui config and notifications', () => {
  const env = { CAPTAIN_HOME: '/h' };
  const from = (text: string | null) => (p: string) => {
    expect(p).toBe('/h/config.json');
    if (text === null) throw new Error('ENOENT');
    return text;
  };

  test('tui.notify from config.json; missing, broken or unknown means all', () => {
    expect(tuiConfig(env, from('{"tui":{"notify":"bell"}}'))).toEqual({ notify: 'bell' });
    expect(tuiConfig(env, from('{"tui":{"notify":"off"},"mcp":{}}'))).toEqual({ notify: 'off' });
    expect(tuiConfig(env, from(null))).toEqual({ notify: 'all' });
    expect(tuiConfig(env, from('{nope'))).toEqual({ notify: 'all' });
    expect(tuiConfig(env, from('{"tui":{"notify":"loud"}}'))).toEqual({ notify: 'all' });
  });

  test('OSC 9 text carries no control characters', () => {
    expect(notifySequence('a\x1b]52;c;x\x07b\x9bc', 'all')).toBe('\x07\x1b]9;a ]52;c;x b c\x07');
    expect(notifySequence('anything', 'bell')).toBe('\x07');
  });

  test('osascript only for Terminal.app on macOS; the text is an argument, not script', () => {
    expect(needsOsascript('darwin', { TERM_PROGRAM: 'Apple_Terminal' })).toBe(true);
    expect(needsOsascript('darwin', { TERM_PROGRAM: 'iTerm.app' })).toBe(false);
    expect(needsOsascript('linux', { TERM_PROGRAM: 'Apple_Terminal' })).toBe(false);
    const args = osascriptArgs('a" & do shell script "x\x07');
    expect(args.at(-1)).toBe('a" & do shell script "x ');
    expect(args.slice(0, -1).join(' ')).not.toContain('do shell script');
  });
});
