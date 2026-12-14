import { CaptainError, kindOf, WaitConditionSchema } from '@captain/protocol';
import type { z } from 'zod';

type Shorthand = (token: string) => unknown;

/**
 * Compact spellings for structured values, keyed by schema rather than by method, so every method
 * that reuses the schema gets the shorthand for free. Anything not listed is given as JSON.
 */
const SHORTHANDS = new Map<z.ZodType, Shorthand>([
  // `r_42ab:idle,exited` → { kind: 'run', id: 'r_42ab', states: ['idle', 'exited'] }
  [
    WaitConditionSchema,
    (token) => {
      if (token.startsWith('{')) return JSON.parse(token) as unknown;
      const sep = token.lastIndexOf(':');
      const id = sep < 0 ? token : token.slice(0, sep);
      const kind = kindOf(id);
      if (sep < 0 || (kind !== 'run' && kind !== 'ask')) {
        throw new CaptainError(
          'usage',
          `cannot read wait condition "${token}"`,
          'write <run id>:<state>[,<state>] or <ask id>:<state>, e.g. r_42ab:idle a_13ef:answered',
        );
      }
      return {
        kind,
        id,
        states: token
          .slice(sep + 1)
          .split(',')
          .filter(Boolean),
      };
    },
  ],
]);

export function shorthandFor(schema: z.ZodType): Shorthand | undefined {
  return SHORTHANDS.get(schema);
}
