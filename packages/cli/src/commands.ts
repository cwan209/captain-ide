import type { MethodDef } from '@captain/protocol';

/** A `cap` command generated from one method-table entry (§10.1). */
export interface Command {
  path: readonly string[];
  method: MethodDef;
}

export interface CommandTable {
  readonly commands: readonly Command[];
  /** Longest command path that prefixes `words`, and the words after it. */
  match(words: readonly string[]): { command: Command; rest: string[] } | null;
  /** Commands whose path starts with these words, for `cap task` → list of task verbs. */
  under(words: readonly string[]): Command[];
}

export function commandPath(m: MethodDef): readonly string[] {
  return m.cli.path ?? m.name.split('.');
}

// `hidden` is optional on CliSpec (internal plumbing such as hook delivery); read it structurally so
// the table works before and after the field exists.
function isHidden(m: MethodDef): boolean {
  return 'hidden' in m.cli && m.cli.hidden === true;
}

/**
 * Build the command table from a method table. Nothing here is per-command: a method added to
 * METHODS shows up in `cap` without touching this package.
 */
export function buildCommands(methods: Readonly<Record<string, MethodDef>>): CommandTable {
  const commands: Command[] = [];
  const byPath = new Map<string, Command>();
  for (const m of Object.values(methods)) {
    if (isHidden(m)) continue;
    const cmd = { path: commandPath(m), method: m };
    const key = cmd.path.join(' ');
    const clash = byPath.get(key);
    if (clash) {
      throw new Error(`CLI path "${key}" is used by ${clash.method.name} and ${m.name}`);
    }
    byPath.set(key, cmd);
    commands.push(cmd);
  }
  commands.sort((a, b) => a.path.join(' ').localeCompare(b.path.join(' ')));
  const longest = Math.max(0, ...commands.map((c) => c.path.length));

  return {
    commands,
    match(words) {
      for (let n = Math.min(longest, words.length); n > 0; n--) {
        const cmd = byPath.get(words.slice(0, n).join(' '));
        if (cmd) return { command: cmd, rest: words.slice(n) };
      }
      return null;
    },
    under(words) {
      return commands.filter((c) => words.every((w, i) => c.path[i] === w));
    },
  };
}
