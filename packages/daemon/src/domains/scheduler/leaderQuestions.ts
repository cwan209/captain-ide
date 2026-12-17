import type { Core } from '@captain/core';
import { shortId, type Actor } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface LeaderQuestionsDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  now(): string;
}

/**
 * A leader that needs the person often says so only in its own terminal and waits (Mac mini 12/17:
 * 2 of 2 times), where someone watching Needs you never sees it. The guide asks for `capi ask`;
 * this is the mechanical net (#173): a leader turn that ends on a question, with no open ask of its
 * own for the person, files its last message as a question to the person. The answer goes back to
 * the leader like any answered ask.
 */
export class LeaderQuestions {
  private readonly d: LeaderQuestionsDeps;
  private off: (() => void) | null = null;

  constructor(deps: LeaderQuestionsDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('run.agent_event', (env) => {
      if (env.event.t !== 'turn_ended' || env.event.lastMessage === undefined) return;
      try {
        this.onTurnEnded(env.runId, env.event.lastMessage);
      } catch (err) {
        this.d.log.warn('could not check a leader turn for a question', {
          runId: env.runId,
          ...errorFields(err),
        });
      }
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  private onTurnEnded(runId: string, text: string): void {
    const core = this.d.core();
    const { run } = core.query.runs.get({ id: runId });
    if (run.role !== 'leader' || run.taskId === null || !asksThePerson(text)) return;
    const author: Actor = `run:${run.id}`;
    const open = core.query.asks
      .list({ state: 'open', limit: 500 })
      .items.some((a) => a.author === author && a.routeTo === 'user');
    if (open) return;
    const { task } = core.query.tasks.get({ id: run.taskId });
    // A tree already finished has nothing to wait on; its last words are not a question (#177).
    if (task.intent === 'done' || task.intent === 'cancelled') return;
    const out = core.cmd.asks.create(
      { actor: author, now: this.d.now() },
      {
        kind: 'question',
        taskId: task.id,
        runId: run.id,
        routeTo: 'user',
        body: `The leader of "${task.title}" (${shortId(task.id)}) is waiting on you:\n${clip(text.trim(), 1500)}`,
      },
    );
    this.d.bus.emit('core.events', out.events);
    this.d.log.info('leader question filed for the person', {
      runId: run.id,
      ask: out.result.ask.id,
    });
  }
}

const DECISION =
  /需要你|请你|请确认|你确认|你来(决定|定)|你决定|等你|由你|要不要|批准|please (confirm|approve|decide|let me know)|let me know|your (call|decision|approval)|should i\b|do you want|which (one|option)/i;

/** The last paragraph of a turn asks the person something: a question mark, or a request to decide. */
export function asksThePerson(text: string): boolean {
  const paragraphs = text.trim().split(/\n\s*\n/);
  const last = paragraphs[paragraphs.length - 1] ?? '';
  return /[?？]/.test(last) || DECISION.test(last);
}

function clip(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}…`;
}
