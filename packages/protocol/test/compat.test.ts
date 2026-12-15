import { describe, expect, it } from 'vitest';
import { SNAPSHOTS } from '../api/index.ts';
import {
  PROTOCOL_STABILITY,
  PROTOCOL_VERSION,
  breakingChanges,
  compareVersions,
  isCompatibleProtocol,
  protocolSurface,
  type JsonSchema,
  type ProtocolSurface,
} from '../src/index.ts';

const snapshots = SNAPSHOTS as ProtocolSurface[];
const major = (v: string) => v.split('.')[0];

describe('frozen protocol (docs/PROTOCOL.md)', () => {
  it('is frozen', () => {
    expect(PROTOCOL_STABILITY).toBe('frozen');
    expect(compareVersions(PROTOCOL_VERSION, '1.0.0')).toBeGreaterThanOrEqual(0);
  });

  it('matches the snapshot of its version: any change needs a version bump and `pnpm protocol:api`', () => {
    const latest = snapshots.at(-1);
    expect(latest?.version, 'run `pnpm protocol:api` after bumping PROTOCOL_VERSION').toBe(
      PROTOCOL_VERSION,
    );
    // Round-trip through JSON so the comparison sees what the snapshot file holds.
    expect(JSON.parse(JSON.stringify(protocolSurface()))).toEqual(latest);
  });

  it('snapshots are in version order', () => {
    const versions = snapshots.map((s) => s.version);
    expect([...versions].sort(compareVersions)).toEqual(versions);
    expect(new Set(versions).size).toBe(versions.length);
  });

  it('within a major version, every snapshot only adds to the one before', () => {
    for (let i = 1; i < snapshots.length; i++) {
      const prev = snapshots[i - 1];
      const next = snapshots[i];
      if (prev === undefined || next === undefined) continue;
      if (major(prev.version) !== major(next.version)) continue;
      expect(breakingChanges(prev, next), `${prev.version} → ${next.version}`).toEqual([]);
    }
  });

  it('leaves test-only hooks out of the promise', () => {
    expect(Object.keys(protocolSurface().methods)).not.toContain('system.clockAdvance');
  });
});

// --- the checker itself ----------------------------------------------------------------------

const base = (): ProtocolSurface =>
  JSON.parse(JSON.stringify(protocolSurface())) as ProtocolSurface;

function method(s: ProtocolSurface, name: string) {
  const m = s.methods[name];
  if (m === undefined) throw new Error(`no ${name}`);
  return m;
}

function props(schema: JsonSchema): Record<string, JsonSchema> {
  return schema['properties'] as Record<string, JsonSchema>;
}

function req(schema: JsonSchema): string[] {
  return schema['required'] as string[];
}

describe('breakingChanges', () => {
  it('finds nothing between identical surfaces', () => {
    expect(breakingChanges(base(), base())).toEqual([]);
  });

  it('allows additions: a method, an optional param, a result field, an enum value, an event type', () => {
    const next = base();
    const get = method(next, 'task.get');
    next.methods['task.fresh'] = get;
    props(get.params)['extra'] = { type: 'string' };
    props(get.result)['extra'] = { type: 'string' };
    req(get.result).push('extra');
    const task = props(props(get.result)['task'] ?? {});
    const intent = task['intent'] as { enum: string[] };
    intent.enum.push('parked');
    next.events.types.push('task.parked');
    next.errors['rate_limited'] = 10;
    expect(breakingChanges(base(), next)).toEqual([]);
  });

  it('flags removals', () => {
    const next = base();
    delete next.methods['task.get'];
    next.events.types = next.events.types.filter((t) => t !== 'task.created');
    delete next.errors['conflict'];
    const r = breakingChanges(base(), next);
    expect(r).toContain('task.get: method removed');
    expect(r).toContain('event type task.created removed');
    expect(r).toContain('error code conflict removed or changed');
  });

  it('flags a removed or newly required param, and a removed or optional result field', () => {
    const next = base();
    const create = method(next, 'task.create');
    delete props(create.params)['brief'];
    req(create.params).push('model');
    const run = method(next, 'run.get');
    const runProps = props(props(run.result)['run'] ?? {});
    delete runProps['model'];
    const runSchema = props(run.result)['run'] ?? {};
    runSchema['required'] = req(runSchema).filter((k) => k !== 'state');
    const r = breakingChanges(base(), next);
    expect(r).toContain('task.create params.brief: removed');
    expect(r).toContain('task.create params.model: now required');
    expect(r).toContain('run.get result.run.model: removed');
    expect(r).toContain('run.get result.run.state: no longer always present');
  });

  it('flags retyped fields, removed enum values and outputs that became nullable', () => {
    const next = base();
    const get = method(next, 'run.get');
    const run = props(props(get.result)['run'] ?? {});
    run['tokensIn'] = { type: 'string' };
    run['adapter'] = { anyOf: [{ type: 'string' }, { type: 'null' }] };
    const state = run['state'] as { enum: string[] };
    state.enum = state.enum.filter((s) => s !== 'stuck');
    const r = breakingChanges(base(), next);
    expect(r).toContain('run.get result.run.tokensIn: type integer → string');
    expect(r).toContain('run.get result.run.adapter: became nullable');
    expect(r).toContain('run.get result.run.state: value "stuck" removed');
  });

  it('flags tightened input bounds and changed patterns, allows loosened ones', () => {
    const next = base();
    const create = method(next, 'task.create');
    const title = props(create.params)['title'] ?? {};
    title['maxLength'] = 100;
    const parent = props(create.params)['parentId'] ?? {};
    parent['pattern'] = '^t_[0-9a-f]{32}$';
    const r = breakingChanges(base(), next);
    expect(r).toContain('task.create params.title: maxLength tightened');
    expect(r).toContain('task.create params.parentId: pattern changed');

    const looser = base();
    const t2 = props(method(looser, 'task.create').params)['title'] ?? {};
    t2['maxLength'] = 500;
    expect(breakingChanges(base(), looser)).toEqual([]);
  });

  it('flags method contract changes: destructive, mutates, permissions, CLI shape', () => {
    const next = base();
    const send = method(next, 'run.send');
    send.destructive = true;
    send.mutates = false;
    send.perm['captain'] = 'own_run';
    send.cli.positional = [];
    send.cli.path = ['run', 'say'];
    const create = method(next, 'task.create');
    create.cli.aliases = {};
    create.cli.fileArgs = [];
    const r = breakingChanges(base(), next);
    expect(r).toEqual(
      expect.arrayContaining([
        'run.send: became destructive (callers need --yes)',
        'run.send: mutates changed',
        'run.send: permission for captain changed any → own_run',
        'run.send: CLI positional 0 changed',
        'run.send: CLI path changed',
        'task.create: CLI alias --parent changed',
        'task.create file arg brief removed',
      ]),
    );
  });

  it('allows a new frame type from the daemon, flags a removed one', () => {
    const next = base();
    const server = next.frames.server['anyOf'] as JsonSchema[];
    server.push({ type: 'object', properties: { t: { type: 'string', const: 'bye' } } });
    expect(breakingChanges(base(), next)).toEqual([]);
    next.frames.server['anyOf'] = server.slice(1);
    expect(breakingChanges(base(), next).length).toBeGreaterThan(0);
  });

  it('handles recursive schemas (watch match predicates)', () => {
    const next = base();
    expect(method(next, 'watch.add').params['$defs']).toBeDefined();
    expect(breakingChanges(base(), next)).toEqual([]);
  });
});

describe('compareVersions', () => {
  it('orders numerically', () => {
    expect(['1.10.0', '1.2.0', '1.0.1', '2.0.0'].sort(compareVersions)).toEqual([
      '1.0.1',
      '1.2.0',
      '1.10.0',
      '2.0.0',
    ]);
  });
});

describe('isCompatibleProtocol', () => {
  it('accepts any client of the same major, older or newer', () => {
    expect(isCompatibleProtocol('1.3.0', '1.0.0')).toBe(true);
    expect(isCompatibleProtocol('1.0.0', '1.4.2')).toBe(true);
    expect(isCompatibleProtocol('1.0.0', '1.0.0')).toBe(true);
  });

  it('rejects another major and anything that is not a version', () => {
    expect(isCompatibleProtocol('1.0.0', '0.4.0')).toBe(false);
    expect(isCompatibleProtocol('1.0.0', '2.0.0')).toBe(false);
    expect(isCompatibleProtocol('1.0.0', '1')).toBe(false);
    expect(isCompatibleProtocol('1.0.0', '')).toBe(false);
    expect(isCompatibleProtocol('x', 'x')).toBe(false);
  });
});
