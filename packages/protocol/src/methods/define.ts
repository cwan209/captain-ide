import type { z } from 'zod';
import type { PermRule } from '../permissions.ts';

/** CLI annotations: the hand-written layer that turns a schema into a usable command (§10.1). */
export interface CliSpec<P> {
  /** Command path; defaults to [noun, verb] from the method name. `['whoami']` for top-level. */
  path?: readonly string[];
  /** Params taken positionally, in order. */
  positional?: readonly (keyof P & string)[];
  /** String params that also accept `--<name>-file <path|->`. */
  fileArgs?: readonly (keyof P & string)[];
  aliases?: Readonly<Record<string, keyof P & string>>;
  /** At least one; the method-table test enforces it. */
  examples: readonly [string, ...string[]];
  /** Plumbing for Captain's own processes (e.g. hook delivery): not generated as a `capi` command. */
  hidden?: boolean;
}

export interface MethodSpec<P extends z.ZodType, R extends z.ZodType> {
  summary: string;
  params: P;
  result: R;
  /** true → supports dryRun and idempotencyKey, and writes events. */
  mutates: boolean;
  /** true → CLI requires --yes, UI asks for confirmation. Implies mutates. */
  destructive?: boolean;
  perm: PermRule;
  cli: CliSpec<z.input<P>>;
}

export interface MethodDef<
  N extends string = string,
  P extends z.ZodType = z.ZodType,
  R extends z.ZodType = z.ZodType,
> extends MethodSpec<P, R> {
  name: N;
}

type Specs = Record<string, MethodSpec<z.ZodType, z.ZodType>>;

export type DefinedMethods<Noun extends string, S extends Specs> = {
  [K in keyof S & string as `${Noun}.${K}`]: S[K] extends MethodSpec<infer P, infer R>
    ? MethodDef<`${Noun}.${K}`, P, R>
    : never;
};

/**
 * Define the methods of one noun: `defineMethods('task', { create: {...} })` gives `task.create`.
 * Keys become verbs, so the method name can't drift from its table key.
 */
export function defineMethods<const Noun extends string, const S extends Specs>(
  noun: Noun,
  specs: S,
): DefinedMethods<Noun, S> {
  const out: Record<string, MethodDef> = {};
  for (const [verb, spec] of Object.entries(specs)) {
    out[`${noun}.${verb}`] = { ...spec, name: `${noun}.${verb}` };
  }
  return out as DefinedMethods<Noun, S>;
}

/** Identity helper so each spec gets its params type inferred for the CLI annotations. */
export function method<P extends z.ZodType, R extends z.ZodType>(
  spec: MethodSpec<P, R>,
): MethodSpec<P, R> {
  return spec;
}
