import { describe, expect, test } from 'vitest';
import { tuiConfig } from '../src/main.ts';
import { notifySequence } from '../src/notify.ts';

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
});
