/**
 * Per-target message buffer (§14.5): lines for one run wait `windowMs` and go out as one message,
 * and a target is woken at most once per `minIntervalMs`; lines arriving meanwhile keep merging.
 */
export class Coalescer {
  private readonly pending = new Map<string, { lines: string[]; timer: NodeJS.Timeout }>();
  private readonly lastSent = new Map<string, number>();
  private readonly windowMs: number;
  private readonly minIntervalMs: number;
  private readonly send: (target: string, lines: readonly string[]) => void;
  private readonly now: () => number;

  constructor(opts: {
    windowMs: number;
    minIntervalMs: number;
    send: (target: string, lines: readonly string[]) => void;
    now?: () => number;
  }) {
    this.windowMs = opts.windowMs;
    this.minIntervalMs = opts.minIntervalMs;
    this.send = opts.send;
    this.now = opts.now ?? Date.now;
  }

  /**
   * `urgent` skips the once-per-interval limit (still merged over `windowMs`): a handover to a
   * leader waited 4 more minutes behind an FYI it had just been sent (Mac mini 12/17).
   */
  add(target: string, line: string, opts: { urgent?: boolean } = {}): void {
    const p = this.pending.get(target);
    if (p !== undefined) {
      if (!p.lines.includes(line)) p.lines.push(line);
      if (opts.urgent === true) {
        clearTimeout(p.timer);
        p.timer = setTimeout(() => {
          this.flush(target);
        }, this.windowMs);
        p.timer.unref();
      }
      return;
    }
    const last = this.lastSent.get(target);
    const wait = Math.max(
      this.windowMs,
      last === undefined || opts.urgent === true ? 0 : last + this.minIntervalMs - this.now(),
    );
    const timer = setTimeout(() => {
      this.flush(target);
    }, wait);
    timer.unref();
    this.pending.set(target, { lines: [line], timer });
  }

  private flush(target: string): void {
    const p = this.pending.get(target);
    if (p === undefined) return;
    this.pending.delete(target);
    this.lastSent.set(target, this.now());
    this.send(target, p.lines);
  }

  stop(): void {
    for (const p of this.pending.values()) clearTimeout(p.timer);
    this.pending.clear();
  }
}
