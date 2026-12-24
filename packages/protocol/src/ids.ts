import { z } from 'zod';

/**
 * Ids are `<prefix>_<uuidv7 as 32 lowercase hex>`, e.g. `t_019b1c2e8f4a7c3d9e0f112233445566`.
 * UUIDv7 keeps them globally unique and time-sortable, so they survive merging machines later.
 *
 * Short form: the first hex digits of a UUIDv7 are the timestamp, so ids created in the same minute
 * share their first 8 digits. Prefix-only short ids would collide constantly. The display form is
 * therefore the *last* 8 digits (random), and resolution accepts a unique prefix or a unique tail.
 */
export const ID_PREFIXES = {
  task: 't',
  run: 'r',
  ask: 'a',
  verdict: 'v',
  comment: 'c',
  commentThread: 'ct',
  wiki: 'w',
  artifact: 'af',
  captainMessage: 'm',
  source: 's',
  subscription: 'sb',
  delivery: 'd',
  cleanupJob: 'cj',
  checkpoint: 'ck',
  token: 'tk',
  /** Since 1.19 (§21). */
  trial: 'tr',
  /** Since 1.56. */
  lesson: 'l',
} as const;

export type IdKind = keyof typeof ID_PREFIXES;
type Prefix = (typeof ID_PREFIXES)[IdKind];

const HEX32 = '[0-9a-f]{32}';
const KIND_BY_PREFIX = new Map<string, IdKind>(
  (Object.entries(ID_PREFIXES) as [IdKind, Prefix][]).map(([k, p]) => [p, k]),
);

const idString = (kind: IdKind) =>
  z.string().regex(new RegExp(`^${ID_PREFIXES[kind]}_${HEX32}$`), `expected a ${kind} id`);

export const TaskIdSchema = idString('task').brand<'TaskId'>();
export const RunIdSchema = idString('run').brand<'RunId'>();
export const AskIdSchema = idString('ask').brand<'AskId'>();
export const VerdictIdSchema = idString('verdict').brand<'VerdictId'>();
export const CommentIdSchema = idString('comment').brand<'CommentId'>();
export const CommentThreadIdSchema = idString('commentThread').brand<'CommentThreadId'>();
export const WikiIdSchema = idString('wiki').brand<'WikiId'>();
export const ArtifactIdSchema = idString('artifact').brand<'ArtifactId'>();
export const CaptainMessageIdSchema = idString('captainMessage').brand<'CaptainMessageId'>();
export const SourceIdSchema = idString('source').brand<'SourceId'>();
export const SubscriptionIdSchema = idString('subscription').brand<'SubscriptionId'>();
export const DeliveryIdSchema = idString('delivery').brand<'DeliveryId'>();
export const CleanupJobIdSchema = idString('cleanupJob').brand<'CleanupJobId'>();
export const TokenIdSchema = idString('token').brand<'TokenId'>();
export const CheckpointIdSchema = idString('checkpoint').brand<'CheckpointId'>();
export const TrialIdSchema = idString('trial').brand<'TrialId'>();
export const LessonIdSchema = idString('lesson').brand<'LessonId'>();

export type TaskId = z.infer<typeof TaskIdSchema>;
export type RunId = z.infer<typeof RunIdSchema>;
export type AskId = z.infer<typeof AskIdSchema>;
export type VerdictId = z.infer<typeof VerdictIdSchema>;
export type CommentId = z.infer<typeof CommentIdSchema>;
export type CommentThreadId = z.infer<typeof CommentThreadIdSchema>;
export type WikiId = z.infer<typeof WikiIdSchema>;
export type ArtifactId = z.infer<typeof ArtifactIdSchema>;
export type CaptainMessageId = z.infer<typeof CaptainMessageIdSchema>;
export type CheckpointId = z.infer<typeof CheckpointIdSchema>;
export type SourceId = z.infer<typeof SourceIdSchema>;
export type SubscriptionId = z.infer<typeof SubscriptionIdSchema>;
export type DeliveryId = z.infer<typeof DeliveryIdSchema>;
export type CleanupJobId = z.infer<typeof CleanupJobIdSchema>;
export type TokenId = z.infer<typeof TokenIdSchema>;
export type TrialId = z.infer<typeof TrialIdSchema>;
export type LessonId = z.infer<typeof LessonIdSchema>;

/** What a user or agent may type where an id is expected: a full id, or `<prefix>_<4+ hex>`. */
export const IdRefSchema = z
  .string()
  .regex(/^[a-z]{1,2}_[0-9a-f]{4,32}$/, 'expected an id or id fragment');
export type IdRef = z.infer<typeof IdRefSchema>;

export function kindOf(id: string): IdKind | null {
  const sep = id.indexOf('_');
  if (sep < 1) return null;
  return KIND_BY_PREFIX.get(id.slice(0, sep)) ?? null;
}

/** Display form: prefix + last 8 hex digits (the random part). */
export function shortId(id: string): string {
  const sep = id.indexOf('_');
  return `${id.slice(0, sep)}_${id.slice(-8)}`;
}

/** Does `ref` (full id or fragment) refer to `id`? Matches a prefix or a tail of the hex part. */
export function idMatches(id: string, ref: string): boolean {
  const a = id.indexOf('_');
  const b = ref.indexOf('_');
  if (a < 1 || b < 1 || id.slice(0, a) !== ref.slice(0, b)) return false;
  const hex = id.slice(a + 1);
  const frag = ref.slice(b + 1);
  return frag.length >= 4 && (hex.startsWith(frag) || hex.endsWith(frag));
}

export interface IdGeneratorOptions {
  now?: () => number;
  random?: (bytes: Uint8Array) => Uint8Array;
}

/**
 * UUIDv7 (RFC 9562) with a monotonic counter in rand_a: ids from one generator are strictly
 * increasing even within the same millisecond, so ORDER BY id equals creation order.
 */
export function createIdGenerator(opts: IdGeneratorOptions = {}) {
  const now = opts.now ?? Date.now;
  const random =
    opts.random ??
    ((b: Uint8Array): Uint8Array => {
      // DOM's lib types getRandomValues more narrowly than Node's; the ui typechecks with DOM.
      globalThis.crypto.getRandomValues(b as Uint8Array<ArrayBuffer>);
      return b;
    });
  let lastMs = -1;
  let counter = 0;

  function uuidv7Hex(): string {
    let ms = now();
    if (ms <= lastMs) {
      ms = lastMs;
      counter += 1;
      if (counter > 0xfff) {
        ms += 1;
        counter = random(new Uint8Array(1))[0] ?? 0;
      }
    } else {
      // Start low so the counter has room to increase within this millisecond.
      counter = (random(new Uint8Array(1))[0] ?? 0) & 0x7f;
    }
    lastMs = ms;

    const bytes = random(new Uint8Array(16));
    bytes[0] = Math.floor(ms / 2 ** 40) & 0xff;
    bytes[1] = Math.floor(ms / 2 ** 32) & 0xff;
    bytes[2] = (ms >>> 24) & 0xff;
    bytes[3] = (ms >>> 16) & 0xff;
    bytes[4] = (ms >>> 8) & 0xff;
    bytes[5] = ms & 0xff;
    bytes[6] = 0x70 | ((counter >>> 8) & 0x0f);
    bytes[7] = counter & 0xff;
    bytes[8] = 0x80 | ((bytes[8] ?? 0) & 0x3f);
    let hex = '';
    for (const byte of bytes) hex += byte.toString(16).padStart(2, '0');
    return hex;
  }

  return {
    newId<K extends IdKind>(kind: K): `${(typeof ID_PREFIXES)[K]}_${string}` {
      return `${ID_PREFIXES[kind]}_${uuidv7Hex()}`;
    },
  };
}

const defaultGenerator = createIdGenerator();

/** New id of the given kind. Cast to the branded type at the call site that creates the entity. */
export function newId<K extends IdKind>(kind: K): `${(typeof ID_PREFIXES)[K]}_${string}` {
  return defaultGenerator.newId(kind);
}
