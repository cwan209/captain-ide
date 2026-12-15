// protocol runs in Node, Electron renderer and the browser. Rather than pull in all of DOM or @types/node,
// declare the few web-standard globals it uses (all available in Node >= 22 and every browser).
declare global {
  var crypto: { getRandomValues<T extends Uint8Array>(array: T): T };

  class TextEncoder {
    encode(input?: string): Uint8Array;
  }
  class TextDecoder {
    constructor(label?: string, options?: { fatal?: boolean });
    decode(input?: Uint8Array): string;
  }
}

export {};
