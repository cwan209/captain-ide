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
  private offs: (() => void)[] = [];
  /**
   * Asks each leader handed to the person (`capi ask route … --route-to user`). Such an ask already
   * puts the matter in Needs you; filing the turn's closing question too showed the same thing
   * twice, and the copy stayed open after the person answered the first (Mac mini 12/17).
   */
  private readonly routed = new Map<string, Set<string>>();

  constructor(deps: LeaderQuestionsDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.offs.length > 0) return;
    this.offs.push(
      this.d.bus.on('core.events', (events) => {
        for (const e of events) {
          if (e.type !== 'ask.routed' || !e.actor.startsWith('run:')) continue;
          const after = e.payload['after'];
          const to =
            typeof after === 'object' && after !== null
              ? (after as { routeTo?: unknown }).routeTo
              : undefined;
          if (to !== 'user') continue;
          const runId = e.actor.slice('run:'.length);
          this.routed.set(runId, (this.routed.get(runId) ?? new Set()).add(e.entityId));
        }
      }),
      this.d.bus.on('run.agent_event', (env) => {
        if (env.event.t !== 'turn_ended' || env.event.lastMessage === undefined) return;
        try {
          this.onTurnEnded(env.runId, env.event.lastMessage);
        } catch (err) {
          this.d.log.warn('could not check a leader turn for a question', {
            runId: env.runId,
            ...errorFields(err),
          });
        }
      }),
    );
  }

  stop(): void {
    for (const off of this.offs) off();
    this.offs = [];
  }

  private onTurnEnded(runId: string, text: string): void {
    const core = this.d.core();
    const { run } = core.query.runs.get({ id: runId });
    if (run.role !== 'leader' || run.taskId === null || !asksThePerson(text)) return;
    const author: Actor = `run:${run.id}`;
    const handed = this.routed.get(run.id) ?? new Set<string>();
    const open = core.query.asks
      .list({ state: 'open', limit: 500 })
      .items.some((a) => a.routeTo === 'user' && (a.author === author || handed.has(a.id)));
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

// A request to the person, not a word that also turns up in status reports: bare 批准 ("新建并批准了"),
// 你决定 ("交给你决定") and 等你 filed two progress reports as questions on the Mac mini (12/17).
const DECISION =
  /需要你(确认|决定|批准|回复|选|看)|请你|请确认|你确认一下|你来(决定|定)|由你(决定|定)|等你(确认|决定|批准|回复|的回复)|要不要|是否同意|请批准|please (confirm|approve|decide|let me know)|let me know|your (call|decision|approval)|should i\b|do you want|which (one|option)/i;

/**
 * Said only to rule something out ("nothing needs you", "不需要你处理") or as a condition for later
 * ("在需要你决定时转交给你", Mac mini 12/17): neither asks anything now.
 */
const NEGATED =
  /(不|无|没有|无需|不用)(需要你|等你|请你)|(如果|若|当|(?<![现正还实存])在|一旦)[^。！!\n]{0,20}(需要你|等你)|(需要你|等你)[^。！!\n]{0,8}(时|的话)|nothing needs you|no (action|decision) needed|\bif (you|your) /i;

/** The last paragraph of a turn asks the person something: a question mark, or a request to decide. */
export function asksThePerson(text: string): boolean {
  const paragraphs = text.trim().split(/\n\s*\n/);
  const last = paragraphs[paragraphs.length - 1] ?? '';
  if (/[?？]/.test(last)) return true;
  return DECISION.test(last) && !NEGATED.test(last);
}

function clip(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}…`;
}
