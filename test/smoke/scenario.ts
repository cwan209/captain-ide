import { z } from 'zod';

/** One run's inputs, shared by the browser and the CLI journey so both test the same thing. */
export interface Scenario {
  nonce: string;
  parentTitle: string;
  /** Lowercase words the agent must answer in capitals: its answer can't be an echo of our prompt. */
  hello: string;
  echo: string;
}

const rnd = (lo: number, hi: number) => lo + Math.floor(Math.random() * (hi - lo));

export function newScenario(): Scenario {
  const nonce = rnd(100_000, 999_999).toString();
  return {
    nonce,
    parentTitle: `Smoke ${nonce}: add a short CONTRIBUTING.md to the repo`,
    // Arithmetic was the first idea; haiku got a four-digit sum wrong once. Capitals it never does.
    hello: `zebra-${rnd(1000, 9999).toString()}`,
    echo: `lynx-${rnd(1000, 9999).toString()}`,
  };
}

export function planMessage(s: Scenario, parentId: string, workerModel: string): string {
  return [
    `Smoke test ${s.nonce}. Plan task ${parentId} ("${s.parentTitle}") into exactly three subtasks with`,
    `\`capi task new --parent ${parentId} --model ${workerModel} --brief "…" "<title>"\`.`,
    `The first subtask: title "Say hello", brief "Reply with only this word in capital letters: ${s.hello}. Do not use any tools. Then wait for my next message."`,
    'Make up the other two from the parent title. Do not start any runs.',
    `When the three exist, reply to me with PLAN-DONE-${s.nonce}.`,
  ].join(' ');
}

export const echoMessage = (s: Scenario) =>
  `Reply with only this word in capital letters: ${s.echo}`;

/** `capi … --json` wraps every answer in {ok, data}. */
export const envelope = <T extends z.ZodType>(data: T) => z.object({ ok: z.literal(true), data });

export const TreeSchema = envelope(
  z.object({
    nodes: z.array(
      z.object({ id: z.string(), parentId: z.string().nullable(), title: z.string() }).loose(),
    ),
  }),
);

/** The three children Captain made: the "Say hello" one to run, another to mark done. */
export function pickChildren(json: string, parentId: string): { helloId: string; otherId: string } {
  const kids = TreeSchema.parse(JSON.parse(json)).data.nodes.filter((n) => n.parentId === parentId);
  if (kids.length !== 3) throw new Error(`expected 3 subtasks, got ${kids.length}`);
  const hello = kids.find((k) => /hello/i.test(k.title));
  if (hello === undefined) throw new Error('no subtask titled "Say hello"');
  return { helloId: hello.id, otherId: kids.find((k) => k.id !== hello.id)?.id ?? '' };
}

export const MINUTE = 60_000;
/** Real Claude is slow on a cold start; these bound one step, not the whole run. */
export const CAPTAIN_PLAN_MS = 6 * MINUTE;
export const AGENT_REPLY_MS = 4 * MINUTE;
