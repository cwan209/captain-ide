import { connect } from 'node:net';

/** Deliver one frame to an agent's inbox socket (one JSON line, spike §2). */
export function deliverToInbox(path: string, frame: unknown, timeoutMs = 2000): Promise<void> {
  return new Promise((resolve, reject) => {
    const sock = connect(path);
    const timer = setTimeout(() => {
      sock.destroy();
      reject(new Error(`inbox ${path}: timed out`));
    }, timeoutMs);
    sock.once('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
    sock.once('connect', () => {
      sock.end(`${JSON.stringify(frame)}\n`, () => {
        clearTimeout(timer);
        resolve();
      });
    });
  });
}
