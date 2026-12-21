import { z } from 'zod';

/** One run's inputs, shared by the browser and the CLI journey so both test the same thing. */
export interface Scenario {
  nonce: string;
  parentTitle: string;
  /**
   * What the agent must answer: a word and a number joined by a dash. The prompt gives the two
   * parts separately, so the answer can't be an echo of our own text in the terminal.
   */
  hello: Answer;
  echo: Answer;
}

export interface Answer {
  /** What we send. */
  ask: string;
  /** What the agent must say (match case-insensitively). */
  want: string;
}

const WORDS = ['ZEBRA', 'LYNX', 'OTTER', 'HERON', 'BISON', 'MOOSE'] as const;

function answer(i: number): Answer {
  const word = WORDS[i % WORDS.length] ?? 'ZEBRA';
  const n = rnd(1000, 9999).toString();
  return {
    ask: `Reply with exactly one word and nothing else: ${word} and ${n} joined by a dash.`,
    want: `${word}-${n}`,
  };
}

const rnd = (lo: number, hi: number) => lo + Math.floor(Math.random() * (hi - lo));

export function newScenario(): Scenario {
  const nonce = rnd(100_000, 999_999).toString();
  return {
    nonce,
    parentTitle: `Smoke ${nonce}: add a short CONTRIBUTING.md to the repo`,
    // Haiku got a four-digit sum wrong once and ignored "in capital letters" once; joining two
    // given parts is the least it can get wrong.
    hello: answer(rnd(0, 3)),
    echo: answer(rnd(3, 6)),
  };
}

export function planMessage(s: Scenario, parentId: string, workerModel: string): string {
  return [
    `Smoke test ${s.nonce}. Plan task ${parentId} ("${s.parentTitle}") into exactly three subtasks with`,
    `\`capi task new --parent ${parentId} --model ${workerModel} --brief "…" --acceptance "…" "<title>"\`.`,
    // The worker must still be live when the smoke test types to it and stops it: with a one-part
    // brief, the daemon's "your turn ended" nudge or the lead handed it over seconds after the
    // answer (Mac mini runs 2fsd62, 5l3etc). Part 2 gives everyone a reason to wait.
    `The first subtask: title "Say hello", brief "This task has two parts. Part 1: ${s.hello.ask} Part 2 is a question I will send you later in this session; the task is only done once you answered it, so until then do not hand it over or mark it done, and if asked, say you are waiting for part 2 (the person knows and will send it, so nobody needs to ask them for it). Do not use any tools.", acceptance "The agent answered part 1 with ${s.hello.want} and answered the user's later part-2 question."`,
    'Make up the other two from the parent title. Do not add dependencies between the subtasks. Do not start any runs.',
    `When the three exist, reply to me with PLAN-DONE-${s.nonce}.`,
  ].join(' ');
}

/** A real PR that stays merged: Captain must report it from the daemon, not from its own gh call. */
export const SMOKE_PR = {
  key: 'cwan209/captain-ide#96',
  url: 'https://github.com/cwan209/captain-ide/pull/96',
} as const;

/** Neutral wording: nothing in it hints at the state or at which command to use. */
export const prQuestion = (marker: string) =>
  `What is the current state of the pull request ${SMOKE_PR.url}? Answer in one or two sentences and end your reply with ${marker}.`;

export const echoMessage = (s: Scenario) => s.echo.ask;

/** Case-insensitive match for an agent's answer in terminal text. */
export const answerPattern = (a: Answer) =>
  new RegExp(a.want.replaceAll(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'i');

/**
 * The agent's own reply in Claude Code: its answer bullet, then the words. The bare answer is not
 * enough: the task's acceptance ("answered part 1 with OTTER-7132") is on screen before it answers.
 */
export const replyPattern = (a: Answer) => new RegExp(`⏺\\s*${answerPattern(a).source}`, 'i');

/** `capi … --json` wraps every answer in {ok, data}. */
export const envelope = <T extends z.ZodType>(data: T) => z.object({ ok: z.literal(true), data });

export const TreeSchema = envelope(
  z.object({
    nodes: z.array(
      z.object({ id: z.string(), parentId: z.string().nullable(), title: z.string() }).loose(),
    ),
  }),
);

/**
 * The three children Captain made: the "Say hello" one to run, another to mark done, and the last
 * one, which the TUI journey keeps from running once the plan is approved.
 */
export function pickChildren(
  json: string,
  parentId: string,
): { helloId: string; otherId: string; lastId: string } {
  const kids = TreeSchema.parse(JSON.parse(json)).data.nodes.filter((n) => n.parentId === parentId);
  if (kids.length !== 3) throw new Error(`expected 3 subtasks, got ${kids.length}`);
  const hello = kids.find((k) => /hello/i.test(k.title));
  if (hello === undefined) throw new Error('no subtask titled "Say hello"');
  const rest = kids.filter((k) => k.id !== hello.id);
  return { helloId: hello.id, otherId: rest[0]?.id ?? '', lastId: rest[1]?.id ?? '' };
}

export const MINUTE = 60_000;
/** Real Claude is slow on a cold start; these bound one step, not the whole run. */
export const CAPTAIN_PLAN_MS = 6 * MINUTE;
export const AGENT_REPLY_MS = 4 * MINUTE;
