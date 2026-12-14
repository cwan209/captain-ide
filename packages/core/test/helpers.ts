import { createIdGenerator } from '@captain/protocol';
import { createCore, openDb, type Core, type Ctx } from '../src/index.ts';

/** Deterministic randomness so a failing property run reproduces from its seed. */
function seededRandom(seed: number) {
  let x = seed >>> 0 || 1;
  return (bytes: Uint8Array) => {
    for (let i = 0; i < bytes.length; i++) {
      x ^= x << 13;
      x ^= x >>> 17;
      x ^= x << 5;
      bytes[i] = x & 0xff;
    }
    return bytes;
  };
}

export interface TestCore extends Core {
  /** A context at the test clock, which advances one second per call. */
  ctx(over?: Partial<Ctx>): Ctx;
}

export function makeCore(seed = 1): TestCore {
  let ms = Date.UTC(2026, 11, 14, 12, 0, 0);
  const ids = createIdGenerator({ now: () => ms, random: seededRandom(seed) });
  let cmd = 0;
  const core = createCore(openDb(':memory:'), {
    newId: (kind) => ids.newId(kind),
    newCmdId: () => `cmd-${++cmd}`,
  });
  return {
    ...core,
    ctx: (over = {}) => {
      ms += 1000;
      return { actor: 'user', now: new Date(ms).toISOString(), ...over };
    },
  };
}

export const TOKEN = 'tok-0123456789abcdef';
let tokens = 0;
export const newToken = () => `${TOKEN}-${++tokens}`;
