import type { Adapter } from '@captain/adapters';

export interface FakeAgentOptions {
  /** test/fake-agent entry (CAPTAIN_TEST_FAKE_AGENT). */
  entry: string;
  nodePath: string;
  hostEnv: Readonly<Record<string, string | undefined>>;
}

/**
 * Test mode only (CAPTAIN_TEST=1): the black-box harness replaces `claude` with its scripted fake
 * agent. Everything else, settings and hooks included, is the real Claude adapter, so the hook
 * path under test is the production one (test/blackbox/README.md).
 */
export function withFakeAgent(adapter: Adapter, opts: FakeAgentOptions): Adapter {
  return {
    ...adapter,
    plan(spec) {
      const plan = adapter.plan(spec);
      const script = opts.hostEnv[`FAKE_AGENT_SCRIPT_${spec.role.toUpperCase()}`] ?? 'default';
      const passthrough: Record<string, string> = {};
      for (const key of ['FAKE_AGENT_SCRIPTS_DIR', 'FAKE_AGENT_LOG_DIR', 'FAKE_AGENT_TRUST']) {
        const v = opts.hostEnv[key];
        if (v !== undefined) passthrough[key] = v;
      }
      return {
        ...plan,
        file: opts.nodePath,
        args: [opts.entry, '--script', script, ...plan.args],
        env: { ...plan.env, ...passthrough },
      };
    },
  };
}
