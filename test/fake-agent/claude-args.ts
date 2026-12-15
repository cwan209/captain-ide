/**
 * The subset of `claude` command-line flags the Captain adapter uses (spike §11). The fake agent
 * accepts the same argv, so the fake adapter is the real Claude adapter with another binary.
 */
export interface ClaudeArgs {
  sessionId: string | null;
  resume: string | null;
  settings: string | null;
  model: string | null;
  messagingSocketPath: string | null;
  print: boolean;
  /** Fake-agent only: script path or name. */
  script: string | null;
  prompt: string | null;
  /** Flags we accept without acting on them; kept for assertions. */
  other: Record<string, string | true>;
}

const WITH_VALUE = new Set([
  '--session-id',
  '--resume',
  '-r',
  '--settings',
  '--model',
  '--effort',
  '--messaging-socket-path',
  '--append-system-prompt',
  '--system-prompt',
  '--permission-mode',
  '--output-format',
  '--input-format',
  '--max-budget-usd',
  '--max-turns',
  '--fallback-model',
  '--script',
  '--setting-sources',
]);

// Variadic in Claude: they swallow following words, which is why the adapter puts `--` before the
// prompt (spike §4). Modelling that here catches an adapter that forgets it.
const VARIADIC = new Set([
  '--allowedTools',
  '--allowed-tools',
  '--disallowedTools',
  '--disallowed-tools',
  '--tools',
  '--add-dir',
  '--mcp-config',
]);

export function parseClaudeArgs(argv: readonly string[]): ClaudeArgs {
  const out: ClaudeArgs = {
    sessionId: null,
    resume: null,
    settings: null,
    model: null,
    messagingSocketPath: null,
    print: false,
    script: null,
    prompt: null,
    other: {},
  };
  const words: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const tok = argv[i] ?? '';
    if (tok === '--') {
      words.push(...argv.slice(i + 1));
      break;
    }
    const eq = tok.startsWith('--') ? tok.indexOf('=') : -1;
    const name = eq > 0 ? tok.slice(0, eq) : tok;
    if (WITH_VALUE.has(name)) {
      const value = eq > 0 ? tok.slice(eq + 1) : (argv[++i] ?? '');
      switch (name) {
        case '--session-id':
          out.sessionId = value;
          break;
        case '--resume':
        case '-r':
          out.resume = value;
          break;
        case '--settings':
          out.settings = value;
          break;
        case '--model':
          out.model = value;
          break;
        case '--messaging-socket-path':
          out.messagingSocketPath = value;
          break;
        case '--script':
          out.script = value;
          break;
        default:
          out.other[name] = value;
      }
    } else if (VARIADIC.has(name)) {
      const values: string[] = [];
      while (i + 1 < argv.length && !(argv[i + 1] ?? '').startsWith('-'))
        values.push(argv[++i] ?? '');
      out.other[name] = values.join(' ');
    } else if (name === '-p' || name === '--print') {
      out.print = true;
    } else if (name.startsWith('-')) {
      out.other[name] = true;
    } else {
      words.push(tok);
    }
  }
  if (words.length > 0) out.prompt = words.join(' ');
  return out;
}
