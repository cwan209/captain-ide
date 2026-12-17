import type { MethodDef } from '@captain/protocol';

/** A `capi` command generated from one method-table entry (§10.1). */
export interface Command {
  path: readonly string[];
  method: MethodDef;
}

export interface CommandTable {
  readonly commands: readonly Command[];
  /** Longest command path that prefixes `words`, and the words after it. */
  match(words: readonly string[]): { command: Command; rest: string[] } | null;
  /** Commands whose path starts with these words, for `capi task` → list of task verbs. */
  under(words: readonly string[]): Command[];
  /**
   * A command spelled the way an agent guesses it: by the method's own name (`capi task addDep`,
   * `capi task update`, `add-dep`) or a common synonym (`task edit`). Only after `match` fails.
   */
  guess(words: readonly string[]): { command: Command; rest: string[] } | null;
}

/** Verbs agents reach for, by the method verb they mean (Captain on the Mac mini, 12/17). */
const SYNONYMS: Readonly<Record<string, string>> = {
  edit: 'update',
  modify: 'update',
  change: 'update',
  patch: 'update',
  add: 'create',
  depend: 'adddep',
  dep: 'adddep',
  adddependency: 'adddep',
  dependon: 'adddep',
  blockedby: 'adddep',
  removedependency: 'removedep',
  rmdep: 'removedep',
};

function verbKey(word: string): string {
  return word.toLowerCase().replace(/[-_]/g, '');
}

export function commandPath(m: MethodDef): readonly string[] {
  return m.cli.path ?? m.name.split('.');
}

// Internal plumbing such as hook delivery (run.signal) is not a command.
function isHidden(m: MethodDef): boolean {
  return m.cli.hidden ?? false;
}

/**
 * Build the command table from a method table. Nothing here is per-command: a method added to
 * METHODS shows up in `capi` without touching this package.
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
    guess(words) {
      const [noun, verb] = words;
      if (noun === undefined || verb === undefined || verb.startsWith('-')) return null;
      const key = SYNONYMS[verbKey(verb)] ?? verbKey(verb);
      const hit = commands.find((c) => {
        const [mNoun, mVerb] = c.method.name.split('.');
        return (
          c.path[0] === noun && mNoun === noun && mVerb !== undefined && verbKey(mVerb) === key
        );
      });
      return hit === undefined ? null : { command: hit, rest: words.slice(2) };
    },
  };
}
