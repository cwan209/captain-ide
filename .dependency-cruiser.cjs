// Package and domain direction rules from docs/TECH_DESIGN.md §4.1.
// Workspace packages are resolved through node_modules symlinks, so rules match both
// `packages/<x>/` and `node_modules/@captain/<x>/`.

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
        'Usually an undeclared workspace dependency (e.g. test importing @captain/protocol without declaring it).',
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
