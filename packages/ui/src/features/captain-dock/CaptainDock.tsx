import type { CaptainMessage, Run } from '@captain/protocol';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { useTransport } from '../../transport/context.tsx';
import { RUN_LABEL, clock, cost, isLive, runStateTone, shortId } from '../../shared/format.ts';
import { XtermView } from '../../shared/terminal/XtermView.tsx';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { Kbd } from '../../shared/ui/Kbd.tsx';
import { BubbleText } from './Bubble.tsx';
import { SLASH_COMMANDS, completions, isTerminalToggle, parseInput } from './slash.ts';
import { dockItems, lastCall, type DockItem } from './turns.ts';

/** Output of our own slash commands: shown to the person only, never sent to Captain. */
interface LocalLine {
  key: string;
  text: string;
  tone: 'muted' | 'bad';
  /** When it was produced, to sit in time order among the messages. */
  at: string;
}

let localSeq = 0;
const local = (text: string, tone: LocalLine['tone'] = 'muted'): LocalLine => ({
  key: `local-${++localSeq}`,
  text,
  tone,
  at: new Date().toISOString(),
});

/** Time of a dock item, for ordering local lines among messages. */
function itemAt(item: DockItem): string {
  return item.kind === 'tools' ? (item.rows[0]?.createdAt ?? '') : item.at;
}

type Entry = { local: false; item: DockItem } | { local: true; line: LocalLine };

/** Messages in their order, with each local line placed after the messages older than it. */
function interleave(items: readonly DockItem[], lines: readonly LocalLine[]): Entry[] {
  const out: Entry[] = [];
  let j = 0;
  for (const item of items) {
    while (j < lines.length && (lines[j]?.at ?? '') < itemAt(item)) {
      const line = lines[j++];
      if (line !== undefined) out.push({ local: true, line });
    }
    out.push({ local: false, item });
  }
  for (; j < lines.length; j++) {
    const line = lines[j];
    if (line !== undefined) out.push({ local: true, line });
  }
  return out;
}

/**
 * The Captain dock (§11, design DECISIONS: chat under the task list). Shows only the conversation
 * with Captain; what it does for agents and the daemon folds away unless it says otherwise with
 * `capi captain say`. Ctrl+` swaps the bubbles for Captain's real terminal (same session).
 */
export function CaptainDock() {
  const transport = useTransport();
  const status = useQuery('captain.status', {}, ['captain', 'run']);
  const history = useQuery('captain.history', { limit: 300 }, ['captain']);
  const send = useMutation('captain.send');
  const terminal = useMutation('captain.terminal');
  const [draft, setDraft] = useState('');
  const [showAll, setShowAll] = useState(false);
  const [rawOpen, setRawOpen] = useState(false);
  const [lines, setLines] = useState<LocalLine[]>([]);
  const [pick, setPick] = useState(0);
  // Only for a resident terminal (below): which of the two views this dock shows.
  const [termView, setTermView] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);

  const run = status.data?.run ?? null;
  const mode = status.data?.mode ?? 'off';
  // v2 (Rust daemon): Captain lives in a terminal from the start and the daemon types messages into
  // it, so "terminal" no longer means the person moved it there. While nobody has taken it over the
  // dock stays a chat and Ctrl+` only switches this dock's view: captain.terminal off would hand
  // the session back, and the TS daemon's meaning of it (go headless) is not what the person asked.
  const resident = mode === 'terminal' && run !== null && !run.takenOver;
  const showTerm = resident ? termView : mode === 'terminal';
  const items = useMemo(
    () => dockItems(history.data?.items ?? [], showAll),
    [history.data, showAll],
  );
  const options = completions(draft);

  // Stay at the bottom as messages arrive, like any chat.
  useEffect(() => {
    const el = listRef.current;
    if (el !== null) el.scrollTop = el.scrollHeight;
  }, [items.length, lines.length, showTerm]);

  const toggleTerminal = useRef<() => void>(() => undefined);
  useEffect(() => {
    toggleTerminal.current = () => {
      if (resident) {
        setTermView((v) => !v);
        return;
      }
      if (terminal.pending) return;
      void terminal.mutate({ on: mode !== 'terminal' });
    };
  });
  useEffect(() => {
    // Capture phase: xterm swallows keys once it has focus, and Ctrl+` must work from inside it.
    const on = (e: KeyboardEvent) => {
      if (!isTerminalToggle(e)) return;
      e.preventDefault();
      e.stopPropagation();
      toggleTerminal.current();
    };
    window.addEventListener('keydown', on, true);
    return () => {
      window.removeEventListener('keydown', on, true);
    };
  }, []);

  const say = (l: LocalLine) => {
    setLines((prev) => [...prev.slice(-30), l]);
  };

  const runOurs = async (name: string, arg: string) => {
    try {
      switch (name) {
        case 'help':
          say(local(SLASH_COMMANDS.map((c) => `/${c.name} ${c.args}  ${c.help}`).join('\n')));
          return;
        case 'all':
          setShowAll((v) => !v);
          return;
        case 'raw':
          setRawOpen((v) => !v);
          return;
        case 'term':
          if (resident) setTermView(true);
          else await terminal.mutate({ on: true });
          return;
        case 'tasks': {
          const { nodes } = await transport.call('task.tree', { depth: 0 });
          say(
            local(
              nodes.length === 0
                ? 'No tasks.'
                : nodes
                    .map((n) => `${shortId(n.id)}  ${n.displayState.padEnd(8)} ${n.title}`)
                    .join('\n'),
            ),
          );
          return;
        }
        case 'ask': {
          const { items: asks } = await transport.call('ask.list', {
            state: 'open',
            routeTo: 'user',
          });
          say(
            local(
              asks.length === 0
                ? 'Nothing is waiting for you.'
                : asks.map((a) => `${shortId(a.id)}  ${a.body.split('\n')[0] ?? ''}`).join('\n'),
            ),
          );
          return;
        }
        case 'run': {
          if (arg === '') throw new Error('usage: /run <task>');
          const r = await transport.call('run.start', { taskId: arg });
          say(local(`Started ${shortId(r.run.id)} on ${arg}.`));
          return;
        }
        case 'kill': {
          if (arg === '') throw new Error('usage: /kill <run>');
          const ok = await transport.confirm({
            title: `Stop run ${arg}?`,
            body: 'The agent gets a chance to exit cleanly, then its process tree is stopped.',
            action: 'Stop run',
            method: 'run.stop',
            params: { id: arg },
          });
          if (!ok) return;
          const r = await transport.call('run.stop', { id: arg }, { confirmed: true });
          say(local(`${shortId(r.run.id)} is ${r.run.state}.`));
          return;
        }
      }
    } catch (err) {
      say(local(err instanceof Error ? err.message : String(err), 'bad'));
    }
  };

  const submit = async (text: string) => {
    const parsed = parseInput(text);
    if (parsed.kind === 'text' && parsed.text === '') return;
    setDraft('');
    setPick(0);
    if (parsed.kind === 'ours') {
      await runOurs(parsed.command.name, parsed.arg);
      return;
    }
    const sent = await send.mutate({ text: parsed.text });
    if (sent?.outcome === 'asked_user') {
      say(local('Not delivered: Captain could not take the message. See Needs you.', 'bad'));
    }
  };

  return (
    <section className="dock" aria-label="Captain chat">
      <header className="dock-head">
        <span className={`dot ${run === null ? 'muted' : runStateTone(run)}`} />
        <span className="dock-title">Captain</span>
        <DockStatus run={run} mode={mode} pending={status.data?.pendingTurns ?? 0} />
        <span className="push" />
        <button
          className={showAll ? 'chip on' : 'chip'}
          aria-pressed={showAll}
          onClick={() => {
            setShowAll((v) => !v);
          }}
        >
          Show all
        </button>
        <button
          className={rawOpen ? 'chip on' : 'chip'}
          aria-pressed={rawOpen}
          onClick={() => {
            setRawOpen((v) => !v);
          }}
        >
          Raw
        </button>
        <button
          className={showTerm ? (resident ? 'chip on' : 'chip on warn') : 'chip'}
          aria-pressed={showTerm}
          disabled={terminal.pending || (run === null && mode !== 'terminal')}
          onClick={() => {
            toggleTerminal.current();
          }}
        >
          Terminal <Kbd>⌃`</Kbd>
        </button>
      </header>

      {showTerm && run !== null && isLive(run) ? (
        <div className="dock-term">
          <XtermView key={run.id} runId={run.id} inputEnabled={run.takenOver} />
          {resident ? (
            <p className="muted dock-hint">
              Captain&apos;s own terminal, the one the TUI shows. Messages from the dock and from
              agents are typed into it; <Kbd>⌃`</Kbd> returns to the chat.
            </p>
          ) : (
            <p className="muted dock-hint">
              Same session as the dock. Type here; <Kbd>⌃`</Kbd> returns to the dock (agent events
              that arrived meanwhile are delivered then).
            </p>
          )}
        </div>
      ) : (
        <div className="dock-body">
          <div className="dock-list" ref={listRef} role="log" aria-live="polite">
            {items.length === 0 && lines.length === 0 ? (
              <p className="muted dock-empty">
                {history.loading
                  ? 'Loading…'
                  : 'No conversation yet. Your first message starts Captain.'}
              </p>
            ) : null}
            {interleave(items, lines).map((e) =>
              e.local ? (
                <pre key={e.line.key} className={`dock-local tone-${e.line.tone}`}>
                  {e.line.text}
                </pre>
              ) : (
                <Item key={e.item.key} item={e.item} />
              ),
            )}
          </div>
          {rawOpen ? <RawView /> : null}
        </div>
      )}

      {showTerm ? null : (
        <form
          className="dock-input"
          onSubmit={(e) => {
            e.preventDefault();
            void submit(draft);
          }}
        >
          {options.length > 0 ? (
            <ul className="dock-complete" role="listbox" aria-label="Commands">
              {options.map((c, i) => (
                <li
                  key={c.name}
                  role="option"
                  aria-selected={i === pick % options.length}
                  className={i === pick % options.length ? 'on' : ''}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    setDraft(`/${c.name}${c.args === '' ? '' : ' '}`);
                  }}
                >
                  <span className="mono">/{c.name}</span>
                  <span className="mono muted">{c.args}</span>
                  <span className="muted">{c.help}</span>
                </li>
              ))}
            </ul>
          ) : null}
          <textarea
            aria-label="Message Captain"
            rows={2}
            placeholder="Message Captain… (/ for commands)"
            value={draft}
            onChange={(e) => {
              setDraft(e.target.value);
              setPick(0);
            }}
            onKeyDown={(e) => {
              if (options.length > 0 && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
                e.preventDefault();
                setPick((p) => p + (e.key === 'ArrowDown' ? 1 : options.length - 1));
                return;
              }
              if (options.length > 0 && e.key === 'Tab') {
                e.preventDefault();
                const c = options[pick % options.length];
                if (c !== undefined) setDraft(`/${c.name}${c.args === '' ? '' : ' '}`);
                return;
              }
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                const c = options[pick % options.length];
                void submit(c?.args === '' ? `/${c.name}` : draft);
              }
            }}
          />
          <div className="dock-actions">
            <button className="btn" disabled={send.pending || draft.trim() === ''}>
              Send
            </button>
            <span className="muted">
              <Kbd>↵</Kbd> send · <Kbd>⇧↵</Kbd> newline · <Kbd>/</Kbd> commands
            </span>
          </div>
          <ErrorLine error={send.error ?? terminal.error} />
        </form>
      )}
      {mode === 'terminal' ? <ErrorLine error={terminal.error} /> : null}
    </section>
  );
}

function DockStatus(props: { run: Run | null; mode: string; pending: number }) {
  const { run, mode, pending } = props;
  if (run === null) return <span className="muted">not started</span>;
  const live = isLive(run);
  return (
    <span className="muted dock-status">
      {live ? RUN_LABEL[run.state] : 'stopped'} · {run.model} · {cost(run)}
      {run.ctxPct === null ? '' : ` · ${Math.round(run.ctxPct)}% ctx`}
      {live && mode === 'terminal' ? ' · in terminal' : ''}
      {pending > 0 ? ` · ${pending} pending` : ''}
    </span>
  );
}

function Item(props: { item: DockItem }) {
  const { item } = props;
  const [open, setOpen] = useState(false);
  switch (item.kind) {
    case 'bubble':
      return (
        <div className={`dock-msg ${item.who}`}>
          <span className="dock-meta">
            {item.who === 'you' ? 'You' : 'Captain'} · {clock(item.at)}
            {item.said ? <span className="badge live">says</span> : null}
          </span>
          <BubbleText who={item.who} text={item.text} said={item.said} />
        </div>
      );
    case 'tools':
      return (
        <div className="dock-fold">
          <button
            className="dock-fold-line"
            aria-expanded={open}
            onClick={() => {
              setOpen((v) => !v);
            }}
          >
            {open ? '▾' : '▸'} Ran {item.rows.length} command{item.rows.length === 1 ? '' : 's'}
            {item.failed > 0 ? <span className="tone-bad"> · {item.failed} failed</span> : null}
            {/* The newest call, so a working Captain shows what it is doing without a click. */}
            {open ? null : <span className="muted dock-fold-last"> · {lastCall(item.rows)}</span>}
          </button>
          {open ? <Rows rows={item.rows} /> : null}
        </div>
      );
    case 'folded':
      return (
        <div className="dock-fold">
          <button
            className="dock-fold-line"
            aria-expanded={open}
            onClick={() => {
              setOpen((v) => !v);
            }}
          >
            {open ? '▾' : '▸'} <span className="dock-origin">{item.origin}</span> {item.title}
            <span className="muted"> · {clock(item.at)}</span>
          </button>
          {open ? <Rows rows={item.rows} /> : null}
        </div>
      );
    case 'note':
      return <div className="dock-note">{item.text}</div>;
  }
}

function Rows(props: { rows: readonly CaptainMessage[] }) {
  return (
    <ul className="dock-rows">
      {props.rows.map((r) => (
        <li key={r.id} className={r.ok === false ? 'tone-bad' : ''}>
          <span className="mono muted">
            {r.kind === 'tool_call' ? '$' : r.kind === 'user_text' ? '›' : '·'}
          </span>{' '}
          {r.body}
        </li>
      ))}
    </ul>
  );
}

/** Every stream-json event of Captain's run, straight from its log (the escape hatch). */
function RawView() {
  const raw = useQuery('captain.raw', { limit: 300 }, ['captain']);
  return (
    <div className="dock-raw" aria-label="Raw events">
      <div className="muted dock-raw-head">
        Raw stream
        {raw.data?.runId === null || raw.data === undefined ? '' : ` · ${shortId(raw.data.runId)}`}
        {raw.data?.truncated === true ? ' · older events not shown' : ''}
      </div>
      {(raw.data?.events ?? []).map((e) => (
        <pre key={e.line} className="mono">
          {JSON.stringify(e.data)}
        </pre>
      ))}
      <ErrorLine error={raw.error} />
    </div>
  );
}
