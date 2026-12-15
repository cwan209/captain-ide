import { type MethodDef, PROTOCOL_VERSION } from '@captain/protocol';
import { z } from 'zod';
import { commandSpec } from './args.ts';
import type { CommandTable } from './commands.ts';
import { typeLabel } from './fields.ts';

export interface LocalCommandInfo {
  path: readonly string[];
  summary: string;
  usage: string;
}

/** `capi help --json`: every command, the method behind it and who may call it (§10.3). */
export function helpIndex(table: CommandTable, local: readonly LocalCommandInfo[]): unknown {
  return {
    protocol: PROTOCOL_VERSION,
    commands: [
      ...table.commands.map((c) => ({
        command: `capi ${c.path.join(' ')}`,
        method: c.method.name,
        summary: c.method.summary,
        mutates: c.method.mutates,
        destructive: c.method.destructive ?? false,
        perm: c.method.perm,
        examples: c.method.cli.examples,
      })),
      ...local.map((l) => ({
        command: `capi ${l.path.join(' ')}`,
        method: null,
        summary: l.summary,
        usage: l.usage,
      })),
    ],
  };
}

export function helpText(
  table: CommandTable,
  local: readonly LocalCommandInfo[],
  words: readonly string[] = [],
): string {
  const cmds = table.under(words);
  const lines = [
    words.length === 0
      ? 'capi: drive Captain from the command line. Every UI action is a command here.'
      : `capi ${words.join(' ')}:`,
    '',
  ];
  const width = Math.max(0, ...cmds.map((c) => c.path.join(' ').length));
  for (const c of cmds) lines.push(`  capi ${c.path.join(' ').padEnd(width)}  ${c.method.summary}`);
  if (words.length === 0) {
    lines.push('');
    for (const l of local) lines.push(`  ${l.usage}\n      ${l.summary}`);
    lines.push(
      '',
      'Global options: --json (envelope {ok,data}|{ok:false,error}), --help, --dry-run, --yes,',
      '  --idempotency-key <k>, --fields a,b, --params <json>.',
      'Exit codes: 0 ok, 2 usage, 3 not found, 4 conflict, 5 forbidden, 6 daemon unavailable,',
      '  7 invalid params, 8 timed out (resume with the cursor), 9 needs --yes.',
    );
  }
  return lines.join('\n');
}

export function commandHelp(method: MethodDef, path: readonly string[]): string {
  const spec = commandSpec(method);
  const pos = spec.positional.map((p) => (p.field.optional ? `[${p.key}]` : `<${p.key}>`));
  const lines = [`capi ${[...path, ...pos].join(' ')} [options]`, '', method.summary, ''];
  const flags = [...spec.flags.values()].filter(
    (f) => !spec.positional.some((p) => p.key === f.name),
  );
  if (flags.length > 0) {
    lines.push('Options:');
    for (const f of flags) {
      const type = f.file ? 'path|-' : f.duration ? 'duration' : typeLabel(f.field.value);
      const target = f.target.join('.');
      const opt =
        f.field.optional || f.file || f.duration || f.target.length > 1 ? '' : ' (required)';
      lines.push(
        `  --${f.name} <${type}>${opt}${f.name.replace(/-/g, '') === target.toLowerCase().replace(/\./g, '') ? '' : `  → ${target}`}`,
      );
    }
    lines.push('');
  }
  if (method.mutates) lines.push('Changes state: supports --dry-run and --idempotency-key.');
  if (method.destructive) lines.push('Destructive: requires --yes.');
  lines.push(
    `Method: ${method.name}. Callers: ${Object.entries(method.perm)
      .map(([k, v]) => `${k}(${v})`)
      .join(', ')}.`,
    '',
    'Examples:',
  );
  for (const ex of method.cli.examples) lines.push(`  ${ex}`);
  return lines.join('\n');
}

/** `capi schema [noun|method]`: JSON Schema for params and results, straight from zod (§10.3). */
export function schemaOf(methods: Readonly<Record<string, MethodDef>>, filter?: string): unknown {
  const selected = Object.values(methods).filter(
    (m) => filter === undefined || m.name === filter || m.name.startsWith(`${filter}.`),
  );
  return {
    protocol: PROTOCOL_VERSION,
    methods: Object.fromEntries(
      selected.map((m) => [
        m.name,
        {
          summary: m.summary,
          mutates: m.mutates,
          destructive: m.destructive ?? false,
          perm: m.perm,
          command: `capi ${(m.cli.path ?? m.name.split('.')).join(' ')}`,
          params: z.toJSONSchema(m.params, { io: 'input', unrepresentable: 'any' }),
          result: z.toJSONSchema(m.result, { unrepresentable: 'any' }),
        },
      ]),
    ),
  };
}
