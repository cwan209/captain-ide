// A client for gpui-kit's UI driver (GPUI_KIT_DRIVER=socket:<path>): one command per line, one JSON
// reply per line. The desktop journey drives the real Captain.app window through it, the way the TUI
// journeys drive `capi tui` through a pty. The driver runs only in a debug build with the `driver`
// feature, so the smoke test builds one next to the installed (release) app.
import { createConnection, type Socket } from 'node:net';
import { z } from 'zod';

const Reply = z.looseObject({
  ok: z.boolean(),
  error: z.string().optional(),
  // `find` answers ok with count 0 when nothing matches.
  count: z.number().optional(),
  elements: z.array(z.looseObject({ label: z.string().nullish() })).optional(),
});
export type DriverReply = z.infer<typeof Reply>;

export class Driver {
  private readonly socket: Socket;
  private buffer = '';
  private readonly waiting: ((line: string) => void)[] = [];
  private closed = false;

  private constructor(socket: Socket) {
    this.socket = socket;
    socket.setEncoding('utf8');
    socket.on('data', (chunk: string) => {
      this.buffer += chunk;
      let nl = this.buffer.indexOf('\n');
      while (nl >= 0) {
        const line = this.buffer.slice(0, nl);
        this.buffer = this.buffer.slice(nl + 1);
        this.waiting.shift()?.(line);
        nl = this.buffer.indexOf('\n');
      }
    });
    socket.on('close', () => {
      this.closed = true;
      for (const w of this.waiting.splice(0)) w('{"ok":false,"error":"driver socket closed"}');
    });
  }

  /** Connect once the app has opened its first window (that is when the driver binds). */
  static async connect(path: string, timeoutMs: number): Promise<Driver> {
    const deadline = Date.now() + timeoutMs;
    let last = '';
    while (Date.now() < deadline) {
      try {
        const socket = await new Promise<Socket>((res, rej) => {
          const s = createConnection(path, () => {
            res(s);
          });
          s.once('error', rej);
        });
        return new Driver(socket);
      } catch (e) {
        last = e instanceof Error ? e.message : String(e);
        await new Promise((r) => setTimeout(r, 300));
      }
    }
    throw new Error(
      `the app's driver socket ${path} did not open within ${String(timeoutMs)} ms (${last})`,
    );
  }

  /** Send one command; resolves with its reply, ok or not. */
  send(command: string): Promise<DriverReply> {
    if (this.closed) return Promise.resolve({ ok: false, error: 'driver socket closed' });
    return new Promise((res) => {
      this.waiting.push((line) => {
        let json: unknown;
        try {
          json = JSON.parse(line);
        } catch {
          json = undefined;
        }
        const parsed = Reply.safeParse(json);
        res(parsed.success ? parsed.data : { ok: false, error: `bad reply: ${line}` });
      });
      this.socket.write(`${command}\n`);
    });
  }

  /** Like send, but a failed command throws with the driver's reason. */
  async must(command: string): Promise<DriverReply> {
    const r = await this.send(command);
    if (!r.ok) throw new Error(`driver: ${command}: ${r.error ?? 'failed'}`);
    return r;
  }

  /** Is `selector` on screen now? */
  async present(selector: string): Promise<boolean> {
    const r = await this.send(`find ${selector}`);
    return r.ok && (r.count ?? 0) > 0;
  }

  /** The accessible labels of what `selector` matches now (empty when nothing does). */
  async labels(selector: string): Promise<string[]> {
    const r = await this.send(`find ${selector}`);
    return (r.elements ?? []).map((e) => e.label ?? '');
  }

  /** True once `selector` is on screen; polls `find` until the deadline. */
  async waitFor(selector: string, timeoutMs: number): Promise<boolean> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      if (await this.present(selector)) return true;
      if (Date.now() >= deadline) return false;
      await new Promise((r) => setTimeout(r, 400));
    }
  }

  close(): void {
    this.socket.end();
  }
}
