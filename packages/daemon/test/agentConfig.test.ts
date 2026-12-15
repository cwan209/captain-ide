import { describe, expect, test } from 'vitest';
import { agentSetupFor, loadAgentConfig, type ReadText } from '../src/agentConfig.ts';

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

  test('bad config is reported, not half-applied', () => {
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
});
