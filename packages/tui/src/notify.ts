import type { DisplayState } from '@captain/protocol';
import { type Data, rootOf } from './model.ts';

/** What the TUI last saw, to tell what changed while you looked elsewhere. */
export interface Seen {
  states: Map<string, DisplayState>;
  asks: Set<string>;
}

export function seenOf(d: Data): Seen {
  return {
    states: new Map(d.nodes.map((n) => [n.id, n.displayState])),
    asks: new Set(d.asks.map((a) => a.id)),
  };
}

export interface Notice {
  text: string;
  /** The top-level task it belongs to; set when that task itself finished (🔵 until seen). */
  finishedRoot?: string;
}

/**
 * Changes worth a bell: a task done or failed, a new ask for you. Only transitions count, so the
 * first load (everything "new") says nothing.
 */
export function notices(prev: Seen, d: Data): Notice[] {
  const out: Notice[] = [];
  for (const n of d.nodes) {
    const was = prev.states.get(n.id);
    if (was === undefined || was === n.displayState) continue;
    if (n.displayState === 'done')
      out.push({
        text: `✅ ${n.title} 完成`,
        ...(n.parentId === null ? { finishedRoot: n.id } : {}),
      });
    else if (n.displayState === 'failed') out.push({ text: `❌ ${n.title} 失败` });
  }
  for (const a of d.asks) {
    if (prev.asks.has(a.id)) continue;
    const task = a.taskId === null ? null : d.nodes.find((n) => n.id === a.taskId);
    const root = task ? d.nodes.find((n) => n.id === rootOf(d, task.id)) : null;
    const body = (a.body.split('\n')[0] ?? '').slice(0, 80);
    out.push({ text: `🙋 ${root?.title ?? 'captain'} 等你：${body}` });
  }
  return out;
}

/** Task titles and ask bodies are not ours: no control characters may reach the terminal. */
export function cleanNotice(text: string): string {
  // eslint-disable-next-line no-control-regex -- stripping control characters is the point
  return text.replace(/[\x00-\x1f\x7f-\x9f]/g, ' ');
}

/** BEL, plus OSC 9 (iTerm2, WezTerm, kitty show it as a desktop notification). */
export function notifySequence(text: string, mode: 'all' | 'bell'): string {
  return mode === 'bell' ? '\x07' : `\x07\x1b]9;${cleanNotice(text)}\x07`;
}

/**
 * Terminal.app shows nothing for OSC 9, so there the TUI asks macOS directly. The text goes in as
 * an argv item, never into the script source, so a task title cannot become AppleScript.
 */
export function osascriptArgs(text: string): string[] {
  return [
    '-e',
    'on run argv',
    '-e',
    'display notification (item 1 of argv) with title "Captain"',
    '-e',
    'end run',
    cleanNotice(text),
  ];
}

/** Terminals known to ignore OSC 9; others (iTerm2, WezTerm, kitty, Ghostty) show it themselves. */
export function needsOsascript(
  platform: string,
  env: Readonly<Record<string, string | undefined>>,
): boolean {
  return platform === 'darwin' && env['TERM_PROGRAM'] === 'Apple_Terminal';
}
