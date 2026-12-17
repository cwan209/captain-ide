import { randomUUID } from 'node:crypto';
import type { AgentEvent, CaptainMessageKind, Origin } from '@captain/protocol';

/** A dock row to record; the service writes it through core. */
export interface ChatRow {
  turnId: string;
  origin: Origin;
  kind: CaptainMessageKind;
  body: string;
  ok?: boolean | null;
}

interface Turn {
  id: string;
  origin: Origin;
  /** The text as written to Captain (tagged), to recognise its user_input event. */
  wire: string;
  /** As the sender wrote it; absent for a turn typed in the terminal. */
  text?: string;
  /** Assistant texts already recorded, so turn_ended's lastMessage isn't recorded twice. */
  texts: Set<string>;
}

/** Tag non-person input so Captain knows who is speaking (§11; the role prompt explains the tags). */
export function wireText(origin: Origin, text: string): string {
  return origin === 'agent' ? `[agent] ${text}` : origin === 'system' ? `[system] ${text}` : text;
}

/**
 * Turn assembly for the dock (§11): which turn each of Captain's neutral events belongs to.
 * Deterministic and agent-neutral: it reads only AgentEvent.
 *
 * Inputs are written in order and answered in order. A message written while Captain works may be
 * merged into the running turn (spike §3); its user_input then says midTurn and the running turn
 * answers both. Stream text and hooks travel separate paths, so the head of the queue is the
 * fallback whenever an event arrives before the user_input that starts its turn.
 */
export class Chat {
  private pending: Turn[] = [];
  private current: Turn | null = null;
  /** Last answer of the last closed turn: a stream copy arriving after Stop is not a new turn. */
  private lastAnswer: string | null = null;

  /** An input about to be written to Captain; returns its turn and the row to record. */
  input(
    origin: Origin,
    text: string,
    /** For Captain only, after the text (the task-sizing skill); the row shows the text alone. */
    extra?: string,
  ): { turnId: string; wire: string; row: ChatRow } {
    const said = wireText(origin, text);
    const turn: Turn = {
      id: randomUUID(),
      origin,
      wire: extra === undefined ? said : `${said}\n\n${extra}`,
      text,
      texts: new Set(),
    };
    this.pending.push(turn);
    return {
      turnId: turn.id,
      wire: turn.wire,
      row: { turnId: turn.id, origin, kind: 'user_text', body: text },
    };
  }

  /** Inputs written but not yet answered. */
  get pendingTurns(): number {
    return (
      this.pending.length + (this.current !== null && !this.pending.includes(this.current) ? 1 : 0)
    );
  }

  /** The turn a `capi captain say` belongs to: the one Captain is working on, if any. */
  sayTurn(): string {
    return (this.current ?? this.pending[0])?.id ?? randomUUID();
  }

  /** Inputs written through the dock that Captain has not answered yet, oldest first. */
  unanswered(): { origin: Origin; text: string }[] {
    const turns =
      this.current !== null && !this.pending.includes(this.current)
        ? [this.current, ...this.pending]
        : this.pending;
    return turns.flatMap((t) => (t.text === undefined ? [] : [{ origin: t.origin, text: t.text }]));
  }

  /** Captain's process went away: nothing pending will be answered by it. */
  reset(): void {
    this.pending = [];
    this.current = null;
    this.lastAnswer = null;
  }

  onEvent(ev: AgentEvent): ChatRow[] {
    switch (ev.t) {
      case 'user_input':
        return this.userInput(ev.text, ev.midTurn);
      case 'assistant_text': {
        const turn = this.active();
        if (turn === null) {
          if (ev.text === this.lastAnswer) return [];
          return this.spontaneous('assistant_text', ev.text);
        }
        turn.texts.add(ev.text);
        return [{ turnId: turn.id, origin: turn.origin, kind: 'assistant_text', body: ev.text }];
      }
      case 'tool_call': {
        const turn = this.active();
        const row: Omit<ChatRow, 'turnId' | 'origin'> = {
          kind: 'tool_call',
          body: ev.summary === '' ? ev.name : ev.summary,
          ok: ev.ok ?? null,
        };
        if (turn === null) return [{ ...row, ...this.newTurn('system') }];
        return [{ ...row, turnId: turn.id, origin: turn.origin }];
      }
      case 'turn_ended': {
        const turn = this.active();
        const last = ev.lastMessage;
        const rows: ChatRow[] = [];
        if (turn === null) {
          if (last !== undefined && last !== '' && last !== this.lastAnswer)
            rows.push(...this.spontaneous('assistant_text', last));
        } else if (last !== undefined && last !== '' && !turn.texts.has(last)) {
          // Interactive runs (Captain in a terminal) only report the final reply.
          rows.push({ turnId: turn.id, origin: turn.origin, kind: 'assistant_text', body: last });
        }
        this.close(turn);
        this.lastAnswer = last ?? null;
        return rows;
      }
      case 'interrupted': {
        const turn = this.active();
        if (turn === null) return [];
        this.close(turn);
        return [{ turnId: turn.id, origin: turn.origin, kind: 'event', body: 'interrupted' }];
      }
      case 'error': {
        const turn = this.active();
        const body = `error (${ev.kind}): ${ev.message}`;
        if (turn === null) return this.spontaneous('event', body);
        return [{ turnId: turn.id, origin: turn.origin, kind: 'event', body }];
      }
      case 'needs_approval':
        // dontAsk never shows a dialog; a refused call comes back as a failed tool_call.
        return [];
      case 'session_started':
      case 'turn_started':
      case 'blocked':
      case 'session_ended':
      case 'usage':
        return [];
    }
  }

  private userInput(text: string, midTurn: boolean): ChatRow[] {
    // A fresh session's first message may carry the checkpoint brief in front of it.
    const i = this.pending.findIndex((t) => t.wire === text || text.endsWith(`\n\n${t.wire}`));
    if (i >= 0) {
      const turn = this.pending[i];
      if (turn === undefined) return [];
      return this.started([turn], midTurn);
    }
    // Several inputs that queued up while Captain worked can reach it as one prompt (joined, or
    // wrapped as a queued message). Recording that prompt as the person's turn put agent and
    // daemon messages in the dock as "you" (#194): match the inputs it carries instead.
    const carried = this.pending.filter((t) => t.wire !== '' && text.includes(t.wire));
    if (carried.length > 0) return this.started(carried, midTurn);
    // Typed into Captain's terminal (/term), or written by someone else. Only the daemon writes
    // the tags, so a tagged prompt is an agent's or the daemon's even when it matches no input.
    const tag = /^\[(agent|system)\] /.exec(text);
    const origin: Origin =
      tag?.[1] === 'agent' ? 'agent' : tag?.[1] === 'system' ? 'system' : 'user';
    const body = tag === null ? text : text.slice(tag[0].length);
    const turn: Turn = { id: randomUUID(), origin, wire: text, texts: new Set() };
    if (!(midTurn && this.current !== null)) this.current = turn;
    return [{ turnId: turn.id, origin, kind: 'user_text', body }];
  }

  /** Inputs Captain took in one prompt; the person's, if among them, owns the answer. */
  private started(turns: readonly Turn[], midTurn: boolean): ChatRow[] {
    const running = midTurn && this.current !== null && !turns.includes(this.current);
    const lead = running ? null : (turns.find((t) => t.origin === 'user') ?? turns[0] ?? null);
    // Merged into the running turn (or into the lead): that turn's answer covers these too.
    this.pending = this.pending.filter((t) => t === lead || !turns.includes(t));
    if (lead !== null) this.current = lead;
    return [];
  }

  private active(): Turn | null {
    return this.current ?? this.pending[0] ?? null;
  }

  private close(turn: Turn | null): void {
    if (turn !== null) this.pending = this.pending.filter((t) => t !== turn);
    this.current = null;
  }

  /** Output nobody asked for (no turn pending): a system turn of its own, open until Stop. */
  private spontaneous(kind: CaptainMessageKind, body: string): ChatRow[] {
    const t = this.newTurn('system');
    if (kind === 'assistant_text') this.current?.texts.add(body);
    return [{ ...t, kind, body }];
  }

  private newTurn(origin: Origin): { turnId: string; origin: Origin } {
    const turn: Turn = { id: randomUUID(), origin, wire: '', texts: new Set() };
    // Later output of the same unprompted stretch joins it instead of starting a turn each.
    this.current = turn;
    return { turnId: turn.id, origin };
  }
}
