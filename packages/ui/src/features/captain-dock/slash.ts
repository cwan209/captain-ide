import { METHODS, type MethodName } from '@captain/protocol';

/**
 * Slash commands in the dock's input (§11). Ours map straight to the method table and never reach
 * Captain or its context; anything else that starts with `/` goes to Claude Code as typed.
 */
export interface SlashCommand {
  name: string;
  /** Argument hint shown in the completion list. */
  args: string;
  /** The method it calls; its summary is the help text, so the two can't drift apart. */
  method: MethodName | null;
  help: string;
}

const cmd = (
  name: string,
  args: string,
  method: MethodName | null,
  help?: string,
): SlashCommand => ({
  name,
  args,
  method,
  help: help ?? (method === null ? '' : METHODS[method].summary),
});

export const SLASH_COMMANDS: readonly SlashCommand[] = [
  cmd('tasks', '', 'task.tree', 'Top-level tasks and their state.'),
  cmd('run', '<task>', 'run.start'),
  cmd('kill', '<run>', 'run.stop'),
  cmd('ask', '', 'ask.list', 'Open questions waiting for you.'),
  cmd('raw', '', 'captain.raw', "Toggle Captain's raw event view."),
  cmd('term', '', 'captain.terminal', 'Open Captain in a terminal (Ctrl+` toggles).'),
  cmd('all', '', null, 'Show or fold everything Captain did for agents and the daemon.'),
  cmd('help', '', null, 'List these commands.'),
];

export type Parsed =
  | { kind: 'text'; text: string }
  | { kind: 'ours'; command: SlashCommand; arg: string }
  /** Not ours: sent to Claude Code, which runs it if headless mode supports it. */
  | { kind: 'passthrough'; text: string };

export function parseInput(input: string): Parsed {
  const text = input.trim();
  if (!text.startsWith('/')) return { kind: 'text', text };
  const m = /^\/(\S+)\s*(.*)$/s.exec(text);
  const name = m?.[1] ?? '';
  const command = SLASH_COMMANDS.find((c) => c.name === name);
  if (command === undefined) return { kind: 'passthrough', text };
  return { kind: 'ours', command, arg: (m?.[2] ?? '').trim() };
}

/** Completion list while the input is a bare `/prefix` (no space yet). */
export function completions(input: string): readonly SlashCommand[] {
  const m = /^\/(\S*)$/.exec(input);
  if (m === null) return [];
  const prefix = m[1] ?? '';
  return SLASH_COMMANDS.filter((c) => c.name.startsWith(prefix));
}

/** Ctrl+` (the design's default) toggles between the dock and Captain's terminal. */
export function isTerminalToggle(
  e: Pick<KeyboardEvent, 'ctrlKey' | 'metaKey' | 'altKey' | 'key' | 'code'>,
): boolean {
  return e.ctrlKey && !e.metaKey && !e.altKey && (e.key === '`' || e.code === 'Backquote');
}
