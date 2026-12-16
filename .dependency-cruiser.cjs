// Package and domain direction rules from docs/TECH_DESIGN.md §4.1 and §4.4.
// Workspace packages are resolved through node_modules symlinks, so rules match both
// `packages/<x>/` and `node_modules/@captain/<x>/`.

/** @param {string} name */
const pkg = (name) => `^(packages/${name}/|node_modules/@captain/${name}/)`;
/** @param {string} name */
const dom = (name) => `^packages/daemon/src/domains/${name}/`;

/** @type {import('dependency-cruiser').IConfiguration} */
module.exports = {
  forbidden: [
    {
      name: 'no-circular',
      severity: 'error',
      from: {},
      to: { circular: true },
    },
    {
      name: 'not-to-unresolvable',
      comment: 'Usually an undeclared workspace dependency (e.g. ui importing @captain/core).',
      severity: 'error',
      from: {},
      to: { couldNotResolve: true },
    },
    {
      name: 'protocol-is-a-leaf',
      comment: 'protocol depends on zod only: no other workspace package, no Node built-ins.',
      severity: 'error',
      from: { path: '^packages/protocol/' },
      to: {
        pathNot: ['^packages/protocol/', 'node_modules/zod/', '(^|/)node_modules/\\.pnpm/zod@'],
      },
    },
    {
      name: 'core-allowed',
      comment: 'core: protocol + better-sqlite3. No adapters, daemon, processes, network, git.',
      severity: 'error',
      from: { path: '^packages/core/' },
      to: {
        path: [pkg('adapters'), pkg('daemon'), pkg('cli'), pkg('tui'), pkg('ui'), pkg('desktop')],
      },
    },
    {
      name: 'core-no-side-effect-builtins',
      severity: 'error',
      from: { path: '^packages/core/src/' },
      to: {
        dependencyTypes: ['core'],
        path: '^(node:)?(child_process|net|http|https|dgram|tls|worker_threads|cluster)$',
      },
    },
    {
      name: 'adapters-allowed',
      comment: 'adapters only translate: protocol only.',
      severity: 'error',
      from: { path: '^packages/adapters/' },
      to: { path: [pkg('core'), pkg('daemon'), pkg('cli'), pkg('tui'), pkg('ui'), pkg('desktop')] },
    },
    {
      name: 'adapters-no-process',
      severity: 'error',
      from: { path: '^packages/adapters/' },
      to: { path: ['^(node:)?child_process$', 'node-pty'] },
    },
    {
      name: 'daemon-allowed',
      severity: 'error',
      from: { path: '^packages/daemon/' },
      to: { path: [pkg('cli'), pkg('tui'), pkg('ui'), pkg('desktop')] },
    },
    {
      name: 'cli-allowed',
      comment: 'the capi CLI is a pure socket client: protocol only, no native modules.',
      severity: 'error',
      from: { path: '^packages/cli/' },
      to: {
        path: [
          pkg('core'),
          pkg('daemon'),
          pkg('adapters'),
          pkg('tui'),
          pkg('ui'),
          pkg('desktop'),
          'better-sqlite3',
          'node-pty',
        ],
      },
    },
    {
      name: 'tui-allowed',
      comment:
        'capi tui is another socket client: protocol and the capi CLI (its client), pure JS, no native modules.',
      severity: 'error',
      from: { path: '^packages/tui/' },
      to: {
        path: [
          pkg('core'),
          pkg('daemon'),
          pkg('adapters'),
          pkg('ui'),
          pkg('desktop'),
          '^electron$',
        ],
      },
    },
    {
      name: 'ui-allowed',
      comment: 'ui is shell-agnostic: protocol only, no electron, no Node built-ins.',
      severity: 'error',
      from: { path: '^packages/ui/' },
      to: {
        path: [
          pkg('core'),
          pkg('daemon'),
          pkg('adapters'),
          pkg('cli'),
          pkg('tui'),
          pkg('desktop'),
          '^electron$',
        ],
      },
    },
    {
      name: 'ui-no-node',
      severity: 'error',
      from: { path: '^packages/ui/' },
      to: { dependencyTypes: ['core'] },
    },
    {
      name: 'desktop-allowed',
      severity: 'error',
      from: { path: '^packages/desktop/' },
      to: { path: [pkg('core'), pkg('daemon'), pkg('adapters'), pkg('cli'), pkg('tui')] },
    },
    {
      name: 'native-modules-only-in-core-daemon',
      severity: 'error',
      from: { pathNot: '^packages/(core|daemon)/' },
      to: { path: ['better-sqlite3', 'node-pty', 'web-tree-sitter'] },
    },

    // daemon domains (§4.4): only through each domain's index.ts (service + lifecycle).
    {
      name: 'daemon-domain-via-index',
      comment: 'Cross-domain calls go through the other domain index.ts, never its internal files.',
      severity: 'error',
      from: { path: '^packages/daemon/src/domains/([^/]+)/' },
      to: {
        path: '^packages/daemon/src/domains/([^/]+)/(?!index\\.ts$)',
        pathNot: '^packages/daemon/src/domains/$1/',
      },
    },
    {
      name: 'daemon-git-is-leaf',
      severity: 'error',
      from: { path: dom('git') },
      to: { path: '^packages/daemon/src/domains/(?!git/)' },
    },
    {
      name: 'daemon-secrets-is-leaf',
      severity: 'error',
      from: { path: dom('secrets') },
      to: { path: '^packages/daemon/src/domains/(?!secrets/)' },
    },
    {
      name: 'daemon-runs-deps',
      severity: 'error',
      from: { path: dom('runs') },
      to: { path: '^packages/daemon/src/domains/(?!runs/)' },
    },
    {
      name: 'blackbox-from-outside',
      comment:
        'Black-box tests and the fake agent drive Captain through the capi CLI and the socket only (§17.2): protocol, no internals.',
      severity: 'error',
      from: { path: '^test/' },
      to: {
        path: [
          pkg('core'),
          pkg('daemon'),
          pkg('adapters'),
          pkg('cli'),
          pkg('tui'),
          pkg('ui'),
          pkg('desktop'),
        ],
      },
    },
    {
      name: 'daemon-captain-deps',
      severity: 'error',
      from: { path: dom('captain') },
      to: { path: '^packages/daemon/src/domains/(?!(captain|runs)/)' },
    },
    {
      name: 'daemon-orchestration-deps',
      severity: 'error',
      from: { path: dom('orchestration') },
      to: { path: '^packages/daemon/src/domains/(?!(orchestration|runs|git)/)' },
    },
    {
      name: 'daemon-subscriptions-deps',
      severity: 'error',
      from: { path: dom('subscriptions') },
      to: { path: '^packages/daemon/src/domains/(?!(subscriptions|runs|git|captain)/)' },
    },
    {
      name: 'daemon-code-deps',
      severity: 'error',
      from: { path: dom('code') },
      to: { path: '^packages/daemon/src/domains/(?!(code|git)/)' },
    },
    {
      name: 'daemon-dashboard-deps',
      severity: 'error',
      from: { path: dom('dashboard') },
      to: { path: '^packages/daemon/src/domains/(?!(dashboard|sources|secrets)/)' },
    },
    {
      name: 'daemon-sources-deps',
      severity: 'error',
      from: { path: dom('sources') },
      to: { path: '^packages/daemon/src/domains/(?!(sources|secrets|git)/)' },
    },
    {
      name: 'daemon-domains-not-to-server',
      comment:
        'Domains never reach up into server/ or lifecycle/; reverse notifications go through bus.ts.',
      severity: 'error',
      from: { path: '^packages/daemon/src/domains/' },
      to: { path: '^packages/daemon/src/(server|lifecycle)/' },
    },
  ],
  options: {
    doNotFollow: { path: 'node_modules' },
    exclude: { path: '(^|/)(dist|coverage)/' },
    tsPreCompilationDeps: true,
    tsConfig: { fileName: 'tsconfig.base.json' },
    enhancedResolveOptions: {
      exportsFields: ['exports'],
      conditionNames: ['import', 'require', 'node', 'default', 'types'],
      extensions: ['.ts', '.tsx', '.js', '.json'],
    },
    reporterOptions: { text: { highlightFocused: true } },
  },
};
