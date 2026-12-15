/**
 * Destructive calls are confirmed in main, never on the renderer's word (§20.6). Transport.confirm
 * shows a native dialog; a yes grants one call of that method within a short window. The call
 * handler consumes the grant and only then forwards `confirmed: true` to the daemon. An XSS can
 * still ask for a dialog, but it can't skip the human click.
 */
export class ConfirmGate {
  private readonly grants = new Map<string, number>();

  private readonly ttlMs: number;
  private readonly now: () => number;

  constructor(ttlMs = 30_000, now: () => number = Date.now) {
    this.ttlMs = ttlMs;
    this.now = now;
  }

  grant(method: string): void {
    this.grants.set(method, this.now() + this.ttlMs);
  }

  /** True once per grant, and only before it expires. */
  consume(method: string): boolean {
    const until = this.grants.get(method);
    this.grants.delete(method);
    return until !== undefined && until >= this.now();
  }
}
