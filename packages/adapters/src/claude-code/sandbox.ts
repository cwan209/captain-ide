/**
 * The agent sandbox (TECH_DESIGN §22.2): Claude Code's own sandbox, Seatbelt on macOS, turned on in
 * each run's settings file. It confines the agent's Bash commands; the Read and Edit tools are not
 * sandboxed, so the same secrets are also denied to them with permission rules.
 *
 * Measured on the Mac mini with Claude Code 2.1.347 (docs/spikes/M2-sandbox.md):
 * - writes outside the run's cwd and temp dir fail; reads of a denyRead path fail;
 * - a Unix socket is reachable only when listed; ps/process info of other processes is denied;
 * - the network is closed except for allowedDomains;
 * - the keychain is NOT closed: Claude's profile allows com.apple.SecurityServer and no setting
 *   removes it. Only an item whose access list leaves out /usr/bin/security is safe (§22.8).
 */
import type { SandboxSpec } from '../types.ts';

/** Top-level entries of captainHome an agent may never write (worktrees/ is the exception). */
const CAPTAIN_HOME_ENTRIES = [
  'user.key',
  'config.json',
  'connectors.json',
  'captain.db',
  'captain.db-wal',
  'captain.db-shm',
  'daemon.epoch',
  'bin',
  'daemon',
  'runtime',
  'runs',
  'spool',
  'logs',
  'backups',
  'snapshots',
  'dashboards',
  'fixtures',
  'secrets',
  'skills',
] as const;

/** Files in the person's home that would run code or change Claude for everyone if written. */
const HOME_WRITE_DENY = [
  'Library/LaunchAgents',
  '.claude',
  '.claude.json',
  '.zshrc',
  '.zshenv',
  '.zprofile',
  '.zlogin',
  '.bashrc',
  '.bash_profile',
  '.profile',
  '.gitconfig',
  '.config/git',
  '.ssh',
] as const;

/** Bash network for an ordinary coding agent: GitHub and the common package registries. */
export const DEFAULT_ALLOWED_DOMAINS: readonly string[] = [
  'github.com',
  '*.github.com',
  '*.githubusercontent.com',
  'registry.npmjs.org',
  'registry.yarnpkg.com',
  'nodejs.org',
  'pypi.org',
  'files.pythonhosted.org',
];

/** Secret files: unreadable from Bash and from the Read tool. */
function secretPaths(s: SandboxSpec): string[] {
  return [
    join(s.captainHome, 'user.key'),
    join(s.captainHome, 'bin', 'captain-keychain'),
    ...(s.secretFiles ?? []),
  ];
}

/** Directories of secrets: tokens for MCP servers and sources (agentConfig.ts in the daemon). */
function secretDirs(s: SandboxSpec): string[] {
  return [join(s.captainHome, 'secrets')];
}

function join(dir: string, ...parts: string[]): string {
  return [dir.replace(/\/+$/, ''), ...parts].join('/');
}

export interface ClaudeSandboxSettings {
  sandbox: {
    enabled: true;
    autoAllowBashIfSandboxed: boolean;
    allowUnsandboxedCommands: boolean;
    filesystem: { denyRead: string[]; allowWrite: string[]; denyWrite: string[] };
    network: { allowUnixSockets: string[]; allowedDomains: string[]; allowLocalBinding?: true };
  };
  permissions: { deny: string[] };
}

export function buildSandbox(s: SandboxSpec): ClaudeSandboxSettings {
  const secrets = secretPaths(s);
  const dirs = secretDirs(s);
  const denyWrite = [
    ...CAPTAIN_HOME_ENTRIES.map((e) => join(s.captainHome, e)),
    ...HOME_WRITE_DENY.map((e) => join(s.userHome, e)),
  ];
  const allowWrite: string[] = [];
  const readOnly = s.readOnlyDirs ?? [];
  if (s.gitCommonDir !== undefined) {
    if (readOnly.length === 0) {
      allowWrite.push(s.gitCommonDir);
      denyWrite.push(join(s.gitCommonDir, 'hooks'), join(s.gitCommonDir, 'config'));
    } else {
      // Leaving it out of allowWrite is not enough: Claude's sandbox opens a repository's git
      // directory to commands run in it by itself (Mac mini 12/16: a leader's `git commit` and
      // `git checkout -b` succeeded). Only an explicit deny closes it.
      denyWrite.push(s.gitCommonDir);
    }
  }
  // A local-path origin (test setups, a bare repo on the same disk): sandboxed `git push` failed
  // with EPERM writing its objects, so subtasks never reached done (Mac mini 12/16–17).
  if (readOnly.length === 0) {
    for (const dir of s.pushDirs ?? []) {
      if (dir === s.gitCommonDir) continue;
      allowWrite.push(dir);
      denyWrite.push(join(dir, 'hooks'), join(dir, 'config'));
    }
  }
  denyWrite.push(...readOnly);
  return {
    sandbox: {
      enabled: true,
      // Inside the sandbox a Bash command needs no prompt. A command the sandbox stops may be
      // retried outside it, and that retry is a permission request like any other: it lands in
      // Needs you instead of failing silently with EPERM (Luke 12/16: out-of-scope work must ask).
      autoAllowBashIfSandboxed: s.autoAllow !== false,
      allowUnsandboxedCommands: s.allowEscape !== false,
      filesystem: { denyRead: [...secrets, ...dirs], allowWrite, denyWrite },
      network: {
        allowUnixSockets: [
          s.socketPath,
          ...(s.sshAgentSocket === undefined ? [] : [s.sshAgentSocket]),
        ],
        allowedDomains: [...s.allowedDomains],
        ...(s.allowLocalBinding === true ? { allowLocalBinding: true as const } : {}),
      },
    },
    // Permission paths: `//` starts an absolute path. Only exact secrets: a broad Edit deny on
    // captainHome is merged into the sandbox and would also close the worktrees under it.
    permissions: {
      deny: [
        ...secrets.flatMap((p) => [`Read(/${p})`, `Edit(/${p})`]),
        ...dirs.flatMap((p) => [`Read(/${p}/**)`, `Edit(/${p}/**)`]),
        `Edit(/${join(s.captainHome, 'config.json')})`,
        ...readOnly.map((d) => `Edit(/${d}/**)`),
        ...(readOnly.length > 0 && s.gitCommonDir !== undefined
          ? [`Edit(/${s.gitCommonDir}/**)`]
          : []),
      ],
    },
  };
}
