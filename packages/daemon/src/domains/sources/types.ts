import type { Change } from '@captain/protocol';
import type { z } from 'zod';

/** What a poll may use besides its config (§14.2). */
export interface PollContext {
  /** Keys this source held after its last poll: a kind can keep following them (a PR that merged). */
  knownKeys: readonly string[];
  /** The previous snapshot of an item, if any. */
  previous(key: string): unknown;
  /** `gh` with the person's login, for kinds that read GitHub. */
  gh(
    args: readonly string[],
    input?: string,
  ): Promise<{ code: number; stdout: string; stderr: string }>;
  signal: AbortSignal;
}

export interface PolledItem<Item> {
  key: string;
  item: Item;
  /** Fast path: same version → no detailed comparison. */
  version?: string;
}

/**
 * A snapshot source kind (§14.2): fetch a full list, say how items are keyed, optionally compare
 * two versions of an item into typed changes. Everything else (schedule, dedupe, baseline) is the
 * generic layer's.
 */
export interface SourceKind<Cfg, Item> {
  kind: string;
  config: z.ZodType<Cfg>;
  poll(cfg: Cfg, ctx: PollContext): Promise<PolledItem<Item>[]>;
  /** Changes for one item, given its previous snapshot (undefined when new). */
  diff(prev: Item | undefined, next: Item): Change[];
  /** Change kind → schema of its data; `watch test` and subscription authors use it. */
  changeKinds: Readonly<Record<string, z.ZodType>>;
}

/** The registry stores kinds with their types erased; each kind parses its own config and items. */
export type AnySourceKind = SourceKind<unknown, unknown>;
