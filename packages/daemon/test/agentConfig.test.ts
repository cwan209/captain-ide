import { describe, expect, test } from 'vitest';
import {
  agentSetupFor,
  loadAgentConfig,
  verifyCommandsFor,
  type ReadText,
} from '../src/agentConfig.ts';

const files =
  (map: Record<string, string>): ReadText =>
  (p) => {
    const v = map[p];
    if (v === undefined) throw new Error(`ENOENT ${p}`);
    return v;
  };

const atlassian = {
  type: 'http',
  url: 'https://mcp.atlassian.com/v2/mcp',
  headers: { Authorization: 'Basic {{secret:atlassian}}' },
};
const config = JSON.stringify({
  mcp: { servers: { atlassian }, roles: { captain: ['atlassian'] } },
});

describe('agent config', () => {
  test('no config.json: no servers, user settings off', () => {
    const { config: c, error } = loadAgentConfig('/h', files({}));
    expect(error).toBeUndefined();
    expect(agentSetupFor(c, 'captain', '/h', files({}))).toEqual({
      loadUserSettings: false,
      skipped: [],
    });
  });

  test("a role's servers get their secret filled in at spawn; other roles get none", () => {
    const read = files({ '/h/config.json': config, '/h/secrets/atlassian': 'dG9rZW4=\n' });
    const { config: c } = loadAgentConfig('/h', read);
    expect(agentSetupFor(c, 'captain', '/h', read).mcpServers).toEqual({
      atlassian: { ...atlassian, headers: { Authorization: 'Basic dG9rZW4=' } },
    });
    expect(agentSetupFor(c, 'worker', '/h', read).mcpServers).toBeUndefined();
  });

  test('a missing secret leaves the server out and says why, the run still starts', () => {
    const read = files({ '/h/config.json': config });
    const { config: c } = loadAgentConfig('/h', read);
    const setup = agentSetupFor(c, 'captain', '/h', read);
    expect(setup.mcpServers).toBeUndefined();
    expect(setup.skipped[0]?.server).toBe('atlassian');
  });

  test('loadUserSettings opts back in to the person’s own Claude settings', () => {
    const read = files({ '/h/config.json': '{"agents":{"loadUserSettings":true}}' });
    expect(agentSetupFor(loadAgentConfig('/h', read).config, 'worker', '/h').loadUserSettings).toBe(
      true,
    );
  });

  test('a bad section is dropped alone; the rest still loads', () => {
    const mixed = JSON.stringify({
      mcp: { servers: { atlassian }, roles: { captain: ['atlassian'] } },
      verify: { commands: ['pnpm verify'] },
      replyStyle: { forbid: [{ pattern: '(unclosed', message: 'x' }] },
      terminal: { keyframeEveryMin: -1 },
    });
    const r = loadAgentConfig('/h', files({ '/h/config.json': mixed }));
    expect(r.config.replyStyle).toBeUndefined();
    expect(r.config.terminal).toBeUndefined();
    expect(r.config.verify?.commands).toEqual(['pnpm verify']);
    expect(r.config.mcp?.roles?.captain).toEqual(['atlassian']);
    expect(r.error).toContain('ignoring "replyStyle"');
    expect(r.error).toContain('ignoring "terminal"');
    expect(loadAgentConfig('/h', files({ '/h/config.json': '[1]' })).error).toMatch(
      /not a JSON object/,
    );
  });

  test('terminal.keyframeEveryMin parses', () => {
    const r = loadAgentConfig(
      '/h',
      files({ '/h/config.json': '{"terminal":{"keyframeEveryMin":2}}' }),
    );
    expect(r.error).toBeUndefined();
    expect(r.config.terminal?.keyframeEveryMin).toBe(2);
  });

  test('a bad mcp section is reported and dropped', () => {
    expect(loadAgentConfig('/h', files({ '/h/config.json': '{' })).error).toMatch(/not JSON/);
    const typo = JSON.stringify({
      mcp: { servers: { atlassian }, roles: { captain: ['atlasian'] } },
    });
    const r = loadAgentConfig('/h', files({ '/h/config.json': typo }));
    expect(r.error).toMatch(/atlasian/);
    expect(r.config).toEqual({});
    const badName = JSON.stringify({ mcp: { servers: { 'a b': atlassian } } });
    expect(loadAgentConfig('/h', files({ '/h/config.json': badName })).error).toBeDefined();
  });

  test('verify commands: a repository’s own list, else the shared one (§15.1)', () => {
    const cfg = JSON.stringify({
      verify: {
        commands: ['make check'],
        repos: { alpha: ['pnpm test'], '/elsewhere/gamma.git': ['cargo test'] },
      },
    });
    const { config: c, error } = loadAgentConfig('/h', files({ '/h/config.json': cfg }));
    expect(error).toBeUndefined();
    expect(verifyCommandsFor(c, '/ws', '/ws/alpha')).toEqual(['pnpm test']);
    expect(verifyCommandsFor(c, '/ws', '/ws/alpha/')).toEqual(['pnpm test']);
    expect(verifyCommandsFor(c, '/ws', '/elsewhere/gamma.git')).toEqual(['cargo test']);
    expect(verifyCommandsFor(c, '/ws', '/ws/beta')).toEqual(['make check']);
    // A symlinked workspace still finds the entry.
    const real = (p: string) => p.replace(/^\/link/, '/ws');
    expect(verifyCommandsFor(c, '/link', '/ws/alpha', real)).toEqual(['pnpm test']);
    expect(verifyCommandsFor({}, '/ws', '/ws/alpha')).toEqual([]);
  });
});
