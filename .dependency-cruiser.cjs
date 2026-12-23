// Package and domain direction rules from docs/TECH_DESIGN.md §4.1.
// Workspace packages are resolved through node_modules symlinks, so rules match both
// `packages/<x>/` and `node_modules/@captain/<x>/`.

/** @param {string} name */
const pkg = (name) => `^(packages/${name}/|node_modules/@captain/${name}/)`;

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
      comment:
        'Usually an undeclared workspace dependency (e.g. ui importing @captain/protocol without declaring it).',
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
      name: 'ui-allowed',
      comment: 'ui is shell-agnostic: protocol only, no electron, no Node built-ins.',
      severity: 'error',
      from: { path: '^packages/ui/' },
      to: { path: '^electron$' },
    },
    {
      name: 'ui-no-node',
      severity: 'error',
      from: { path: '^packages/ui/' },
      to: { dependencyTypes: ['core'] },
    },

    {
      name: 'blackbox-from-outside',
      comment:
        'Black-box tests and the fake agent drive Captain through the capi CLI and the socket only (§17.2): protocol, no internals.',
      severity: 'error',
      from: { path: '^test/' },
      to: { path: pkg('ui') },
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
