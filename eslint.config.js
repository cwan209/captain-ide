// @ts-check
// Lint rules from docs/TECH_DESIGN.md §4.5 and §4.10. Everything is `error`: a warning is a rule nobody follows.
import js from '@eslint/js';
import globals from 'globals';
import reactHooks from 'eslint-plugin-react-hooks';
import tseslint from 'typescript-eslint';

const NODE_BUILTINS = [
  'node:*',
  'fs',
  'path',
  'os',
  'child_process',
  'net',
  'crypto',
  'http',
  'https',
];

/** @param {string[]} patterns @param {string} message */
const restrict = (patterns, message) => ({ group: patterns, message });

export default tseslint.config(
  {
    ignores: [
      '**/node_modules/**',
      '**/dist/**',
      '**/dist-web/**',
      'coverage/**',
      'design/**',
      'docs/**',
    ],
  },

  js.configs.recommended,
  ...tseslint.configs.strictTypeChecked,
  ...tseslint.configs.stylisticTypeChecked,
  {
    languageOptions: {
      parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname },
    },
    linterOptions: { reportUnusedDisableDirectives: 'error' },
    rules: {
      // Async: a dropped promise in the daemon is a swallowed error.
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/no-misused-promises': 'error',
      '@typescript-eslint/await-thenable': 'error',
      // Types: external data is `unknown` + zod, never `any`; no `!`.
      '@typescript-eslint/no-explicit-any': 'error',
      '@typescript-eslint/no-non-null-assertion': 'error',
      '@typescript-eslint/switch-exhaustiveness-check': [
        'error',
        { considerDefaultExhaustiveForUnions: false, requireDefaultForNonUnion: false },
      ],
      '@typescript-eslint/consistent-type-imports': ['error', { fixStyle: 'inline-type-imports' }],
      '@typescript-eslint/consistent-type-definitions': ['error', 'interface'],
      '@typescript-eslint/restrict-template-expressions': ['error', { allowNumber: true }],
      // Modules: named exports only.
      'no-restricted-exports': [
        'error',
        {
          restrictDefaultExports: {
            direct: true,
            named: true,
            defaultFrom: true,
            namedFrom: true,
            namespaceFrom: true,
          },
        },
      ],
      // Misc.
      eqeqeq: ['error', 'always'],
      'prefer-const': 'error',
      'no-console': 'error',
    },
  },

  // Root config files are plain JS outside any tsconfig.
  {
    files: ['*.js', '*.cjs', '*.mjs'],
    ...tseslint.configs.disableTypeChecked,
    languageOptions: {
      ...tseslint.configs.disableTypeChecked.languageOptions,
      globals: globals.node,
    },
    rules: { ...tseslint.configs.disableTypeChecked.rules, 'no-restricted-exports': 'off' },
  },
  { files: ['*.cjs'], languageOptions: { sourceType: 'commonjs' } },

  // protocol runs in every process, including the browser: no Node built-ins.
  {
    files: ['packages/protocol/**/*.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [restrict(NODE_BUILTINS, 'protocol runs in every process: no Node built-ins.')],
        },
      ],
    },
  },

  // React rules of hooks for the UI.
  {
    files: ['packages/ui/**/*.tsx', 'packages/ui/src/**/*.ts'],
    plugins: { 'react-hooks': reactHooks },
    rules: { ...reactHooks.configs.recommended.rules },
  },

  // Tool configs (vite, playwright) must default-export.
  {
    files: ['**/vite.config.ts', '**/vite.*.config.ts', '**/playwright.config.ts'],
    rules: { 'no-restricted-exports': 'off' },
  },

  // ui must run in Electron and in a plain browser: only Transport, never electron or node.
  {
    files: ['packages/ui/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            restrict(
              ['electron', 'electron/*', ...NODE_BUILTINS],
              'ui is shell-agnostic: talk to the daemon through Transport only.',
            ),
          ],
        },
      ],
      'no-restricted-globals': [
        'error',
        { name: 'fetch', message: 'ui talks to the daemon through Transport only.' },
      ],
    },
  },

  // desktop renderer runs in the sandboxed page: no Node, no electron (it only sees the bridge).
  {
    files: ['packages/desktop/src/renderer/**/*.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            restrict(
              ['electron', 'electron/*', ...NODE_BUILTINS],
              'the renderer is a sandboxed page: talk to main through window.captainBridge.',
            ),
          ],
        },
      ],
    },
  },

  // preload is sandboxed too: electron's renderer modules only, no Node built-ins.
  {
    files: ['packages/desktop/src/preload/**/*.ts', 'packages/desktop/src/shared/**/*.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            restrict(NODE_BUILTINS, 'sandboxed preload: Node built-ins are not available.'),
          ],
        },
      ],
    },
  },

  // adapters only translate; spawning processes is the Supervisor's job.
  {
    files: ['packages/adapters/**/*.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            restrict(
              ['child_process', 'node:child_process', 'node-pty', '@lydell/node-pty'],
              'adapters only translate; the daemon Supervisor spawns processes.',
            ),
          ],
        },
      ],
    },
  },

  // core commands are synchronous transactions: no await inside (§5).
  {
    files: ['packages/core/src/**/commands.ts'],
    rules: {
      'no-restricted-syntax': [
        'error',
        {
          selector: 'AwaitExpression',
          message:
            'core commands run inside a synchronous db.transaction(): do IO before the command.',
        },
        {
          selector:
            'FunctionDeclaration[async=true], ArrowFunctionExpression[async=true], FunctionExpression[async=true]',
          message: 'core commands are synchronous.',
        },
      ],
    },
  },

  // Only daemon/src/domains/git/{git,gh}.ts may spawn git or gh. Other files may not import child_process at all;
  // the Supervisor and git module are the allowed spawners.
  {
    files: ['packages/daemon/src/**/*.ts'],
    ignores: [
      'packages/daemon/src/domains/git/git.ts',
      'packages/daemon/src/domains/git/gh.ts',
      'packages/daemon/src/domains/runs/supervisor.ts',
      'packages/daemon/src/domains/runs/ptyProcess.ts',
      'packages/daemon/src/domains/runs/pipeProcess.ts',
      'packages/daemon/src/domains/sources/kinds/command.ts',
      // verify.commands from the person's config.json, in a task's worktree (§4.10, #102).
      'packages/daemon/src/domains/verify/shell.ts',
    ],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            restrict(
              ['child_process', 'node:child_process', 'node-pty', '@lydell/node-pty'],
              'Spawn through git/git.ts, git/gh.ts or the runs Supervisor.',
            ),
          ],
        },
      ],
    },
  },

  // Tests may use non-null assertions on fixtures they just built.
  {
    files: ['packages/*/test/**/*.ts'],
    rules: { '@typescript-eslint/no-non-null-assertion': 'off' },
  },
);
