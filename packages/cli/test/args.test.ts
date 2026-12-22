import { defineMethods, method, METHODS, type MethodDef } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { z } from 'zod';
import { extractGlobals, parseDuration, parseParams, validateParams } from '../src/args.ts';
import { buildCommands } from '../src/commands.ts';
import { shellSplit } from './support.ts';

const table = buildCommands(METHODS);
// A `.json` file is a plan in parts, the one file argument that is not plain text.
const noFiles = {
  readFile: (path: string) => (path.endsWith('.json') ? '{"goal":"Ship it"}' : 'FILE CONTENT'),
  readStdin: () => 'STDIN CONTENT',
};

function parse(line: string): { method: string; params: unknown } {
  const words = shellSplit(line);
  expect(words[0]).toBe('capi');
  const { globals, rest } = extractGlobals(words.slice(1), {});
  const hit = table.match(rest);
  if (!hit) throw new Error(`no command for ${line}`);
  const m = hit.command.method;
  return { method: m.name, params: validateParams(m, parseParams(m, hit.rest, globals, noFiles)) };
}

describe('generated commands', () => {
  test('every example in the method table parses into valid params for its own method', () => {
    for (const m of Object.values(METHODS) as MethodDef[]) {
      if (m.cli.hidden === true) continue;
      for (const ex of m.cli.examples) {
        expect(parse(ex).method, ex).toBe(m.name);
      }
    }
  });

  test('flags map to camelCase params, aliases and nested patch fields', () => {
    expect(parse('capi task new "Add login page" --parent t_7f3a --model sonnet').params).toEqual({
      title: 'Add login page',
      parentId: 't_7f3a',
      model: 'sonnet',
    });
    expect(parse('capi task set t_9c1d --intent verify --expect-version 7').params).toEqual({
      id: 't_9c1d',
      expectVersion: 7,
      patch: { intent: 'verify' },
    });
  });

  test('--x-file reads a file, - reads stdin', () => {
    expect(parse('capi task new T --brief-file brief.md').params).toMatchObject({
      brief: 'FILE CONTENT',
    });
    expect(parse('capi run send r_42ab --text-file -').params).toMatchObject({
      text: 'STDIN CONTENT',
    });
  });

  test('wait shorthand and durations', () => {
    expect(
      parse('capi wait --any r_42ab:idle,exited a_13ef:answered --timeout 90s').params,
    ).toEqual({
      any: [
        { kind: 'run', id: 'r_42ab', states: ['idle', 'exited'] },
        { kind: 'ask', id: 'a_13ef', states: ['answered'] },
      ],
      timeoutMs: 90_000,
    });
    expect(parseDuration('250ms')).toBe(250);
    expect(parseDuration('5m')).toBe(300_000);
    expect(() => parseDuration('soon')).toThrow(/duration/);
  });

  test('booleans, --no-x, arrays of enums, null for nullable params', () => {
    expect(parse('capi run list --live --states working,idle').params).toEqual({
      live: true,
      states: ['working', 'idle'],
    });
    expect(parse('capi run list --no-live').params).toEqual({ live: false });
    expect(parse('capi run list --live false').params).toEqual({ live: false });
    expect(parse('capi captain terminal --on true').params).toEqual({ on: true });
    expect(parse('capi captain terminal --on=false').params).toEqual({ on: false });
    expect(parse('capi task move t_9c1d null --expect-version 2').params).toEqual({
      id: 't_9c1d',
      newParentId: null,
      expectVersion: 2,
    });
  });

  test('--params JSON is merged under the flags', () => {
    expect(
      parse(
        `capi task set t_9c1d --params '{"expectVersion":3,"patch":{"title":"x"}}' --intent done`,
      ).params,
    ).toEqual({
      id: 't_9c1d',
      expectVersion: 3,
      patch: { title: 'x', intent: 'done' },
    });
  });

  test('a JSON object flag keeps the nested flags given before it', () => {
    expect(
      parse(`capi task set t_9c1d --repo alpha --patch '{"title":"x"}' --expect-version 1`).params,
    ).toEqual({ id: 't_9c1d', expectVersion: 1, patch: { repo: 'alpha', title: 'x' } });
  });

  test('usage errors carry a hint', () => {
    expect(() => parse('capi task new T --parnt t_7f3a')).toThrow(/unknown option --parnt/);
    expect(() => parse('capi task new two words')).toThrow(/unexpected argument: words/);
    expect(() => parse('capi task set t_9c1d --expect-version seven')).toThrow(/expects a number/);
  });

  test('schema errors become validation errors with the failing field', () => {
    try {
      parse('capi task set t_9c1d --intent sideways --expect-version 1');
      expect.unreachable();
    } catch (e) {
      expect(e).toMatchObject({ code: 'validation', data: { issues: [{ path: 'patch.intent' }] } });
    }
  });

  test('globals are found anywhere and CAP_OUTPUT=json turns on --json', () => {
    expect(extractGlobals(['task', '--json', 'tree', '-y'], {}).globals).toMatchObject({
      json: true,
      yes: true,
    });
    expect(extractGlobals(['task', 'tree'], { CAP_OUTPUT: 'json' }).globals.json).toBe(true);
    expect(extractGlobals(['x', '--', '--json'], {}).rest).toEqual(['x', '--', '--json']);
  });
});

describe('command table', () => {
  test('a method added to the table becomes a command with no cli change (#17)', () => {
    // Exactly how a domain adds a method in protocol; nothing in cli knows about it.
    const extra = defineMethods('widget', {
      spin: method({
        summary: 'Spin a widget for a while.',
        params: z.object({ id: z.string(), speed: z.int(), dryish: z.boolean().optional() }),
        result: z.object({ spun: z.boolean() }),
        mutates: true,
        perm: { user: 'any' },
        cli: { positional: ['id'], examples: ['capi widget spin w_1234 --speed 3'] },
      }),
    });
    const t = buildCommands({ ...METHODS, ...extra });
    const hit = t.match(['widget', 'spin', 'w_1', '--speed', '3', '--dryish']);
    if (!hit) throw new Error('widget spin is not a command');
    expect(hit.command.method.name).toBe('widget.spin');
    expect(
      parseParams(hit.command.method, hit.rest, extractGlobals([], {}).globals, noFiles),
    ).toEqual({
      id: 'w_1',
      speed: 3,
      dryish: true,
    });
  });

  test('hidden methods get no command; clashing paths are a startup error', () => {
    const hidden = {
      'run.signal': {
        name: 'run.signal',
        summary: 'Internal hook delivery.',
        params: z.object({}),
        result: z.object({}),
        mutates: true,
        perm: { user: 'any' },
        cli: { hidden: true, examples: ['capi run signal'] },
      } as MethodDef,
    };
    expect(buildCommands(hidden).commands).toHaveLength(0);
    const clash = {
      'a.x': {
        ...hidden['run.signal'],
        name: 'a.x',
        cli: { path: ['same'], examples: ['capi same'] },
      },
      'b.y': {
        ...hidden['run.signal'],
        name: 'b.y',
        cli: { path: ['same'], examples: ['capi same'] },
      },
    } as Record<string, MethodDef>;
    expect(() => buildCommands(clash)).toThrow(/used by a.x and b.y/);
  });
});
