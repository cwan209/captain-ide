import { createHash } from 'node:crypto';
import { mkdir, open, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { RunPolicy } from '@captain/adapters';
import type { Core } from '@captain/core';
import {
  CaptainError,
  isTerminal,
  isLive,
  shortId,
  type Actor,
  type CaptainMessage,
  type CaptainMode,
  type Event,
  type Origin,
  type ParsedParamsOf,
  type ResultOf,
  type Run,
  type RunId,
  type TaskId,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import {
  DANGEROUS_BASH,
  endedForRestart,
  GIT_WRITES,
  type RunsService,
  type SendOutcome,
} from '../runs/index.ts';
import { ensureTaskSizingSkill, taskSizingPointer } from './skills.ts';
import { Chat, type ChatRow, wireText } from './chat.ts';
import { buildDigest, primeText, writeCheckpointFiles } from './checkpoint.ts';
import { quietTree, routineEnd } from './news.ts';

/**
 * "Coordinate, don't implement" as a guard against mistakes (§11): only read tools exist, and Bash
 * runs without asking only for `capi` and a few read-only commands. dontAsk refuses the rest instead
 * of showing a dialog nobody would see. The real boundary is the sandbox (§22.2).
 *
 * Its sandbox still approves other commands it runs (Luke 12/16: don't limit Captain's Bash to
 * capi), so writing is closed by other means (Luke 12/16: Captain set out to raise a PR itself):
 * its workspace and git directory are read-only, and git writes, PR changes and the dangerous list
 * are refused. Code and PRs are a worker's, through a task.
 */
export const CAPTAIN_POLICY: RunPolicy = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  allowRules: [
    'Read',
    'Grep',
    'Glob',
    'Bash(capi:*)',
    'Bash(git status:*)',
    'Bash(git log:*)',
    'Bash(ls:*)',
  ],
  denyRules: [
    ...DANGEROUS_BASH,
    ...GIT_WRITES,
    ...['create', 'edit', 'ready', 'close', 'reopen', 'comment', 'review'].map(
      (c) => `Bash(gh pr ${c}*)`,
    ),
  ],
  permissionMode: 'dontAsk',
  readOnlyCwd: true,
  noUserMcp: true,
};

/** Bytes of a run log the raw view reads from the end; older lines are reported as truncated. */
const RAW_TAIL_BYTES = 4 * 1024 * 1024;

export interface CaptainServiceDeps {
  core(): Core;
  runs: RunsService;
  bus: Bus;
  log: Logger;
  workspace: string;
  model: string;
  /** Written at shutdown so the next daemon resumes Captain (`captain-resume.json`). */
  stateFile: string;
  /** Captain's home: checkpoint digests and task snapshots go under snapshots/ (§5.7). */
  home?: string;
  /** When to remind Captain to checkpoint (§11; config `captain.checkpointEveryMin/AtCtxPct`). */
  checkpointEveryMs?: number;
  checkpointAtCtxPct?: number;
  /** Captain's questions to the person close unanswered after this (default 72 h). */
  askTtlMs?: number;
  /** The reply language the reply style check holds Captain to (null: none); read at each start. */
  replyLanguage?: () => 'zh' | 'en' | null;
  /** The scheduler starts approved trees' leaders and workers (config `scheduler.enabled`). */
  schedulerOn?: boolean;
  now?: () => string;
}

interface Pending {
  origin: Origin;
  text: string;
}

/**
 * Captain as a long-lived headless run (§11): starts on the first message, resumes its session
 * after a restart, tags every input with its origin and files Captain's output under the turn that
 * caused it. Talks to processes only through RunsService.
 */
export class CaptainService {
  private runId: RunId | null = null;
  private mode: CaptainMode = 'off';
  private readonly chat = new Chat();
  /** `<session>|<hash>`: the task-sizing skill text that Captain session has been given. */
  private skillSeen = '';
  /** Agent and system input that arrived while the person had Captain in a terminal. */
  private backlog: Pending[] = [];
  /** Between stopping one Captain process and starting the next (dock ⇄ terminal). */
  private switching = false;
  /** The current run got SessionStart: Claude opened its session (a failed resume never does). */
  private sessionUp = false;
  /** The first message the current run was launched with, to retry it on a fresh session. */
  private launchBrief = '';
  /** A session `--resume` could not open; the next launch starts fresh instead. */
  private badSession: string | null = null;
  /** A Captain run that wrote a rotating checkpoint: replaced once its current turn ends. */
  private rotateAfter: RunId | null = null;
  /** `run|checkpoint` already reminded, so one reminder per session and checkpoint. */
  private nudged: string | null = null;
  private nudgeTimer: NodeJS.Timeout | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  private readonly d: CaptainServiceDeps;
  private readonly now: () => string;
  private readonly offs: (() => void)[] = [];

  constructor(deps: CaptainServiceDeps) {
    this.d = deps;
    this.now = deps.now ?? (() => new Date().toISOString());
    this.offs.push(
      deps.bus.on('run.agent_event', (env) => {
        if (env.runId !== this.runId) return;
        if (env.event.t === 'session_started') this.sessionUp = true;
        for (const row of this.chat.onEvent(env.event)) this.record(env.runId, row);
        if (env.event.t === 'turn_ended' && this.rotateAfter === env.runId) {
          void this.rotate().catch((err: unknown) => {
            this.d.log.error('captain rotation failed', errorFields(err));
          });
        }
      }),
      deps.bus.on('core.events', (events) => {
        this.onCoreEvents(events);
      }),
    );
  }

  dispose(): void {
    for (const off of this.offs.splice(0)) off();
    if (this.nudgeTimer !== null) clearInterval(this.nudgeTimer);
    this.nudgeTimer = null;
  }

  /** One thing at a time: starting, switching and sending must not interleave. */
  private serial<T>(fn: () => Promise<T>): Promise<T> {
    const next = this.queue.then(fn, fn);
    this.queue = next.catch(() => undefined);
    return next;
  }

  private live(): Run | null {
    if (this.runId === null) return null;
    const run = this.d.runs.get(this.runId);
    return isLive(run.state) || run.state === 'queued' ? run : null;
  }

  private record(runId: RunId, row: ChatRow, actor: Actor = 'system'): CaptainMessage {
    const out = this.d.core().cmd.captain.addMessage(
      { actor, now: this.now() },
      {
        runId,
        turnId: row.turnId,
        origin: row.origin,
        kind: row.kind,
        body: row.body,
        ok: row.ok ?? null,
      },
    );
    this.d.bus.emit('core.events', out.events);
    return out.result.message;
  }

  private note(runId: RunId, body: string): void {
    this.record(runId, { turnId: this.chat.sayTurn(), origin: 'system', kind: 'event', body });
  }

  status(): ResultOf<'captain.status'> {
    const run =
      this.runId === null ? this.d.core().query.captain.latestRun() : this.d.runs.get(this.runId);
    return {
      run,
      mode: this.live() === null ? 'off' : this.mode,
      pendingTurns: this.chat.pendingTurns,
      lastCheckpointAt: this.d.core().query.captain.latestCheckpoint()?.createdAt ?? null,
    };
  }

  /**
   * `capi captain checkpoint` (§11): store Captain's note with the daemon's digest, write the files,
   * and (rotate, the default) replace the session once its current turn is over, so the next one
   * starts small from `capi captain prime`. Only a headless Captain rotates: a terminal belongs to
   * the person.
   */
  async checkpoint(
    callerRun: RunId | null,
    p: ParsedParamsOf<'captain.checkpoint'>,
  ): Promise<ResultOf<'captain.checkpoint'>> {
    const live = this.live();
    const now = this.now();
    const rotate = (p.rotate ?? true) && live !== null && this.mode === 'headless';
    const out = this.d.core().cmd.captain.checkpoint(
      { actor: callerRun === null ? 'user' : 'captain', now },
      {
        runId: live?.id ?? null,
        note: p.note,
        digest: buildDigest(this.d.core(), p.note, now),
        rotate,
      },
    );
    this.d.bus.emit('core.events', out.events);
    const { checkpoint } = out.result;
    let files: string[] = [];
    if (this.d.home !== undefined) {
      try {
        files = await writeCheckpointFiles(
          this.d.core(),
          this.d.home,
          this.d.workspace,
          checkpoint,
        );
      } catch (err) {
        // The checkpoint is in the database either way; files are a convenience copy.
        this.d.log.warn('checkpoint files not written', errorFields(err));
      }
    }
    if (live !== null) this.note(live.id, `Checkpoint ${shortId(checkpoint.id)} written`);
    if (!rotate) return { checkpoint, files, rotation: 'none' };
    // Captain calling this is mid-turn (it is a tool call): wait for the turn to end. The person
    // calling it while Captain is idle: rotate now.
    if (callerRun === null && live.state === 'idle') {
      await this.rotate(live.id);
      return { checkpoint, files, rotation: 'done' };
    }
    this.rotateAfter = live.id;
    return { checkpoint, files, rotation: 'pending' };
  }

  prime(): ResultOf<'captain.prime'> {
    const latest = this.d.core().query.captain.latestCheckpoint();
    const fromPerson = this.d
      .core()
      .query.captain.history({ limit: 500 })
      .items.findLast((m) => m.origin === 'user' && m.kind === 'user_text');
    return {
      text: primeText(latest, fromPerson?.createdAt ?? null),
      checkpointId: latest?.id ?? null,
    };
  }

  /** End the session that checkpointed and start a fresh one from the checkpoint. */
  private rotate(expected?: RunId): Promise<void> {
    return this.serial(async () => {
      const target = expected ?? this.rotateAfter;
      this.rotateAfter = null;
      const live = this.live();
      if (live === null || target === null || live.id !== target || this.mode !== 'headless') {
        return;
      }
      await this.stopForSwitch(live);
      // Through deliver, so the first input is a dock row: it is what makes the new session one
      // that can be resumed later (resumableRun).
      const { runId } = await this.deliver({
        origin: 'system',
        text: 'Continue from the checkpoint above. Nothing new has arrived yet.',
      });
      this.note(runId, `Fresh session from the checkpoint (was ${shortId(live.id)})`);
    });
  }

  /** Remind Captain to checkpoint after a while or when its context fills up (§11). */
  startCheckpointNudges(tickMs = 60_000): void {
    if (this.nudgeTimer !== null) return;
    this.nudgeTimer = setInterval(() => {
      this.nudgeCheck();
      try {
        this.expireAsks();
      } catch (err) {
        this.d.log.warn('expiring Captain asks failed', errorFields(err));
      }
    }, tickMs);
    this.nudgeTimer.unref();
  }

  private nudgeCheck(): void {
    const live = this.live();
    if (live === null || this.mode !== 'headless' || this.rotateAfter !== null) return;
    const last = this.d.core().query.captain.latestCheckpoint();
    const key = `${live.id}|${last?.id ?? ''}`;
    if (this.nudged === key) return;
    const since = Math.max(
      Date.parse(last?.createdAt ?? live.startedAt ?? live.createdAt),
      Date.parse(live.startedAt ?? live.createdAt),
    );
    const age = Date.parse(this.now()) - since;
    const every = this.d.checkpointEveryMs ?? 120 * 60_000;
    const atPct = this.d.checkpointAtCtxPct ?? 70;
    const full = live.ctxPct !== null && live.ctxPct >= atPct;
    if (age < every && !full) return;
    // Idle since the last checkpoint (nothing from the person or an agent): a checkpoint would only
    // restate the old one, and the fresh session would re-ask its open questions. Seen on the Mac
    // mini: 11 rotations in 36 idle hours, ~$10, the same three questions asked again each time.
    if (!full && !this.activeSince(last === null ? 0 : Date.parse(last.createdAt))) return;
    this.nudged = key;
    const why = full
      ? `your context is ${Math.round(live.ctxPct ?? 0)}% full`
      : 'it has been a while';
    void this.notify(
      'system',
      `Checkpoint time (${why}). Run \`capi captain checkpoint --note "<what the next session must know that the task tree and asks don't say>"\`. After this turn a fresh session continues from it.`,
    );
  }

  /**
   * Questions Captain asked the person that nobody answered within the TTL close as dismissed.
   * A question nobody answers for days is not waiting on them any more; leaving it open kept it in
   * every checkpoint and had each fresh session ask again.
   */
  private expireAsks(): void {
    const ttl = this.d.askTtlMs ?? 72 * 3_600_000;
    const now = Date.parse(this.now());
    const core = this.d.core();
    const open = core.query.asks.list({ state: 'open', routeTo: 'user', limit: 500 }).items;
    for (const a of open) {
      if (a.author !== 'captain' || a.kind !== 'question') continue;
      if (now - Date.parse(a.createdAt) < ttl) continue;
      const out = core.cmd.asks.dismiss(
        { actor: 'system', now: this.now() },
        { id: a.id, reason: `expired: no answer in ${hours(ttl)}` },
      );
      if (out.events.length > 0) this.d.bus.emit('core.events', out.events);
    }
  }

  /** Something the person or an agent sent Captain after `since` (ms). The daemon's own notes don't count. */
  private activeSince(since: number): boolean {
    const page = this.d.core().query.captain.history({ limit: 200 }).items;
    return page.some(
      (m) =>
        m.kind === 'user_text' &&
        (m.origin === 'user' || m.origin === 'agent') &&
        Date.parse(m.createdAt) > since,
    );
  }

  history(p: ParsedParamsOf<'captain.history'>): ResultOf<'captain.history'> {
    return this.d.core().query.captain.history(p);
  }

  /** The person typed in the dock. */
  send(text: string): Promise<{ turnId: string; runId: RunId; outcome: SendOutcome }> {
    return this.serial(async () => {
      if (this.mode === 'terminal' && this.live() !== null) {
        throw new CaptainError(
          'conflict',
          'Captain is open in a terminal',
          'type there, or press Ctrl+` to bring it back to the dock',
        );
      }
      return this.deliver({ origin: 'user', text });
    });
  }

  /**
   * The person's words wrapped by the daemon (plan comments, a sent-back plan's note). Like a dock
   * message it starts Captain when it is off, but the daemon wrote it, so it is a `[system]` turn:
   * sent as the person's, the whole instruction block showed in the dock as if they typed it (#194).
   */
  relay(text: string): Promise<void> {
    return this.serial(async () => {
      if (this.mode === 'terminal' && this.live() !== null) {
        this.backlog.push({ origin: 'system', text });
        return;
      }
      await this.deliver({ origin: 'system', text });
    });
  }

  /** Input from agents (`agent`) or the daemon (`system`); dropped when Captain isn't running. */
  notify(origin: 'agent' | 'system', text: string): Promise<void> {
    return this.serial(async () => {
      if (this.live() === null || this.switching) return;
      if (this.mode === 'terminal') {
        this.backlog.push({ origin, text });
        return;
      }
      await this.deliver({ origin, text });
    }).catch((err: unknown) => {
      this.d.log.warn('captain notify failed', errorFields(err));
    });
  }

  private async deliver(
    p: Pending,
  ): Promise<{ turnId: string; runId: RunId; outcome: SendOutcome }> {
    const live = this.live();
    const skill = p.origin === 'user' ? await this.skillUpdate(live?.sessionRef ?? null) : null;
    const extra = [skill?.note, p.origin === 'user' ? languageNudge(p.text) : undefined]
      .filter((x): x is string => x !== undefined)
      .join('\n\n');
    const { turnId, wire, row } = this.chat.input(
      p.origin,
      p.text,
      extra === '' ? undefined : extra,
    );
    if (live !== null) {
      this.record(live.id, row);
      const outcome = await this.d.runs.sendToRun(live.id, wire, p.origin);
      if (skill !== null) this.skillSeen = `${live.sessionRef ?? ''}|${skill.hash}`;
      return { turnId, runId: live.id, outcome };
    }
    // Not running: this message starts it (or resumes its session) as the first input.
    const run = await this.launch({ brief: wire, interactive: false });
    if (skill !== null) this.skillSeen = `${run.sessionRef ?? ''}|${skill.hash}`;
    this.record(run.id, row);
    return { turnId, runId: run.id, outcome: run.state === 'queued' ? 'queued' : 'delivered' };
  }

  /** `capi captain say`: Captain chose to tell the person something (§11). */
  say(callerRun: RunId, text: string): { message: CaptainMessage } {
    const run = this.d.runs.get(callerRun);
    if (run.role !== 'captain') throw new CaptainError('forbidden', 'only Captain may say');
    const message = this.record(
      run.id,
      { turnId: this.chat.sayTurn(), origin: 'captain_say', kind: 'assistant_text', body: text },
      'captain',
    );
    return { message };
  }

  /**
   * The task-sizing skill, when this Captain run has not seen its current text. Asking Captain to
   * re-read the file was not enough (Mac mini 12/16: Haiku read it once and missed an edit), so
   * the daemon hands it the new text with the person's next message.
   */
  private async skillUpdate(
    session: string | null,
  ): Promise<{ hash: string; note: string } | null> {
    if (this.d.home === undefined) return null;
    const path = await ensureTaskSizingSkill(this.d.home);
    let text: string;
    try {
      text = await readFile(path, 'utf8');
    } catch {
      return null;
    }
    const hash = createHash('sha256').update(text).digest('hex').slice(0, 16);
    if (session !== null && this.skillSeen === `${session}|${hash}`) return null;
    return {
      hash,
      note: `[system] Your task-sizing skill (${path}) as it is now; follow this version for the request above:\n\n${text.trim()}`,
    };
  }

  /** Captain's policy, pointing it at the task-sizing skill in its home and its drafts directory. */
  private async policy(): Promise<RunPolicy> {
    const lang = this.d.replyLanguage?.() ?? null;
    const reply = lang === null ? {} : { replyLanguage: lang };
    if (this.d.home === undefined) return { ...CAPTAIN_POLICY, ...reply };
    const path = await ensureTaskSizingSkill(this.d.home);
    const drafts = await ensureDrafts(this.d.home);
    return {
      ...CAPTAIN_POLICY,
      ...captainDrafts(drafts),
      ...reply,
      appendPrompt: `${taskSizingPointer(path)}\n\n${draftsPointer(drafts)}`,
    };
  }

  /** Start Captain, resuming the newest Captain session when there is one. */
  private async launch(opts: { brief: string; interactive: boolean }): Promise<Run> {
    const latest = this.d.core().query.captain.latestRun();
    const kept = this.d.core().query.captain.resumableRun();
    // A session that wrote a rotating checkpoint is finished: the next one starts from the
    // checkpoint instead of resuming it.
    const cp = this.d.core().query.captain.latestCheckpoint();
    const rotatedRef =
      cp !== null && cp.rotate && cp.runId !== null ? this.d.runs.get(cp.runId).sessionRef : null;
    const resumable =
      kept !== null && kept.sessionRef !== this.badSession && kept.sessionRef !== rotatedRef
        ? kept
        : null;
    const prime = resumable === null ? this.prime().text : '';
    const run = await this.d.runs.startRun(
      {
        taskId: null,
        role: 'captain',
        brief: prime === '' || opts.brief === '' ? opts.brief : `${prime}\n\n${opts.brief}`,
        model: latest?.model ?? this.d.model,
        cwd: this.d.workspace,
        policy: await this.policy(),
        ...(resumable === null
          ? {}
          : {
              resume:
                opts.brief === ''
                  ? { from: resumable.id }
                  : { from: resumable.id, note: opts.brief },
            }),
        ...(opts.interactive ? { interactive: true } : {}),
      },
      'system',
    );
    this.runId = run.id;
    this.mode = opts.interactive ? 'terminal' : 'headless';
    this.sessionUp = false;
    this.launchBrief = opts.brief;
    // A resume that fails at once can end before runId was set, and its run.ended was ignored.
    const now = this.d.runs.get(run.id);
    if (isTerminal(now.state)) this.ended(now);
    this.note(
      run.id,
      `${resumable === null ? 'Captain started' : 'Captain resumed its session'}${opts.interactive ? ' in a terminal' : ''} (${shortId(run.id)}, ${run.model})`,
    );
    return run;
  }

  /** `/term` and Ctrl+`: the same session, in a pty the person types into, or back in the dock. */
  terminal(on: boolean): Promise<ResultOf<'captain.terminal'>> {
    return this.serial(async () => {
      const live = this.live();
      if (on) {
        if (live !== null && this.mode === 'terminal') return { run: live, mode: this.mode };
        const untrusted = new CaptainError(
          'conflict',
          `Claude has not been trusted in ${this.d.workspace}`,
          'open `claude` there once and trust the folder; Captain stays in the dock',
        );
        // Check before stopping anything: the dock keeps working when the terminal cannot open.
        if (await this.d.runs.trustBlocked(this.d.workspace)) throw untrusted;
        const cut = await this.stopForSwitch(live);
        // The terminal session picks up what the dock turn was doing instead of sitting idle.
        const run = await this.launch({ brief: resumeBrief(cut), interactive: true });
        if (run.state === 'queued') {
          // Trust changed between the check and the spawn: drop the queued run, back to the dock.
          await this.stopForSwitch(run);
          await this.launch({ brief: '', interactive: false });
          throw untrusted;
        }
        return { run: this.d.runs.takeover(run.id, true, 'user'), mode: this.mode };
      }
      if (live !== null && this.mode === 'headless') return { run: live, mode: this.mode };
      const cut = await this.stopForSwitch(live);
      const run = await this.launch({ brief: '', interactive: false });
      // Unanswered dock messages go first, as they were sent; then what came in meanwhile.
      const backlog = [...cut, ...this.backlog.splice(0)];
      for (const p of backlog) await this.deliver(p);
      return { run: this.d.runs.get(run.id), mode: this.mode };
    });
  }

  /**
   * Stop Captain to move it between dock and terminal. Returns the dock messages it had not
   * answered: stopping mid-turn used to drop them, so a switch while it worked left the person
   * with no reply and no sign why (Mac mini, 12/15).
   */
  private async stopForSwitch(live: Run | null): Promise<Pending[]> {
    if (live === null) return [];
    const cut = this.chat.unanswered();
    this.switching = true;
    try {
      await this.d.runs.stopRun(live.id);
    } finally {
      this.switching = false;
    }
    this.chat.reset();
    if (cut.length > 0) {
      this.d.log.info('captain switched mid-turn; unanswered messages carried over', {
        run: live.id,
        count: cut.length,
      });
      this.note(
        live.id,
        `Captain was interrupted to switch views; ${String(cut.length)} unanswered message${cut.length === 1 ? '' : 's'} carried over`,
      );
    }
    return cut;
  }

  /**
   * Startup (§7.2, after reconcile): resume Captain if the last daemon left it running, either
   * by crashing (its run is `interrupted`) or by shutting down (the state file names it). No
   * first message, so the resume costs no turn.
   */
  async recover(): Promise<void> {
    let named: string | null = null;
    try {
      const raw: unknown = JSON.parse(await readFile(this.d.stateFile, 'utf8'));
      if (typeof raw === 'object' && raw !== null) {
        const r = (raw as { resume?: unknown }).resume;
        if (typeof r === 'string') named = r;
      }
    } catch {
      /* no state file: nothing was running at shutdown */
    }
    await rm(this.d.stateFile, { force: true });
    const latest = this.d.core().query.captain.latestRun();
    if (latest === null || latest.sessionRef === null) return;
    if (latest.state !== 'interrupted' && latest.id !== named) return;
    // Nothing Claude kept to resume: the next message starts a fresh session instead.
    if (this.d.core().query.captain.resumableRun() === null) return;
    await this.serial(async () => {
      const run = await this.launch({ brief: '', interactive: false });
      if (this.runId === run.id) this.note(run.id, 'Resumed after the daemon restarted');
    });
  }

  /** Daemon shutdown: remember that Captain was running, before the Supervisor stops it. */
  async beforeShutdown(): Promise<void> {
    const live = this.live();
    if (live === null) return;
    this.switching = true;
    try {
      await writeFile(this.d.stateFile, `${JSON.stringify({ resume: live.id })}\n`, {
        mode: 0o600,
      });
    } catch (err) {
      // Not fatal: the next daemon just won't resume Captain until the person writes to it.
      this.d.log.warn('captain resume state not written', errorFields(err));
    }
  }

  /** The raw stream-json events of a Captain run, from its log (the dock's escape hatch). */
  async raw(p: ParsedParamsOf<'captain.raw'>): Promise<ResultOf<'captain.raw'>> {
    const runId = p.runId ?? this.runId ?? this.d.core().query.captain.latestRun()?.id ?? null;
    if (runId === null) return { runId: null, events: [], truncated: false };
    const run = this.d.runs.get(runId);
    if (run.role !== 'captain')
      throw new CaptainError('validation', `${runId} is not a Captain run`);
    const path = join(this.d.runs.runDir(run.id), 'output.log');
    const read = await readTail(path, RAW_TAIL_BYTES);
    if (read === null) return { runId: run.id, events: [], truncated: false };
    const { text, truncated } = read;
    const lines = text.split(/\r?\n/);
    if (truncated) lines.shift(); // probably cut in the middle
    const events: ResultOf<'captain.raw'>['events'] = [];
    lines.forEach((line, i) => {
      const t = line.trim();
      if (!t.startsWith('{')) return;
      try {
        events.push({ line: i, data: JSON.parse(t) as unknown });
      } catch {
        /* stderr or a partial line */
      }
    });
    const limit = p.limit ?? 500;
    return {
      runId: run.id,
      events: events.slice(-limit),
      truncated: truncated || events.length > limit,
    };
  }

  /** Captain exits, agents' runs end, tasks change state, asks routed to Captain (§11). */
  private onCoreEvents(events: readonly Event[]): void {
    for (const e of events) {
      try {
        this.onCoreEvent(e);
      } catch (err) {
        this.d.log.warn('captain: event not handled', { type: e.type, ...errorFields(err) });
      }
    }
  }

  /** The current Captain process is gone (not by a dock ⇄ terminal switch). */
  private ended(run: Run): void {
    const exit = run.exitCode === null ? '' : `, exit ${run.exitCode}`;
    this.chat.reset();
    this.runId = null;
    this.mode = 'off';
    if (run.resumedFrom !== null && !this.sessionUp) {
      // `--resume` could not open the session (Claude: "No conversation found"). Never try it
      // again; a message that was waiting on this start goes to a fresh session instead.
      this.badSession = run.sessionRef;
      const brief = this.launchBrief;
      this.note(
        run.id,
        `Could not resume Captain's session (${run.state}${exit}); ${brief === '' ? 'the next message starts a fresh one' : 'starting a fresh one'}`,
      );
      if (brief !== '') {
        void this.serial(() => this.launch({ brief, interactive: false })).catch((err: unknown) => {
          this.d.log.error('captain: fresh start failed', errorFields(err));
        });
      }
      return;
    }
    this.note(run.id, `Captain stopped (${run.state}${exit})`);
  }

  /**
   * A task as Captain reads it in an event: with who created it. Told only "Task … is now done",
   * Captain took a task the person made by hand for a stranger and asked them to confirm where it
   * came from (#194).
   */
  private taskRef(task: { id: TaskId; title: string }): string {
    const by = this.d.core().query.events.creatorOf('task', task.id);
    return `${shortId(task.id)} "${task.title}"${by === null ? '' : ` (created by ${creatorLabel(by)})`}`;
  }

  private quietTree(taskId: TaskId): boolean {
    const core = this.d.core();
    return quietTree(core.query.tasks.nodes(), taskId, this.d.schedulerOn === true, (id) =>
      core.query.events.approvedFromDraft(id),
    );
  }

  private onCoreEvent(e: Event): void {
    if (e.type === 'run.ended' && e.entityId === this.runId) {
      if (this.switching) return;
      this.ended(this.d.runs.get(this.runId));
      return;
    }
    if (this.live() === null) return;
    const ownActor = this.runId === null ? null : `run:${this.runId}`;
    if (e.actor === 'captain' || e.actor === ownActor) return;
    if (e.type === 'run.ended') {
      const run = this.d.runs.get(e.entityId);
      // Stopped at the trust dialog and started again by the daemon: nothing for Captain to do.
      if (run.role === 'captain' || endedForRestart(run)) return;
      const task =
        run.taskId === null ? null : this.d.core().query.tasks.get({ id: run.taskId }).task;
      if (task !== null && routineEnd(run, task.intent) && this.quietTree(task.id)) return;
      const exit = run.exitCode === null ? '' : ` (exit ${run.exitCode})`;
      // A plan check runs as a verifier; named by its role, Captain told the person "the verifier
      // finished" about a draft nobody had verified (#194).
      const job = run.purpose === 'plan_check' ? 'plan check' : run.role;
      void this.notify(
        'agent',
        `Run ${shortId(run.id)} (${job}${task === null ? '' : ` on task ${this.taskRef(task)}`}) ended: ${run.state}${exit}.`,
      );
      return;
    }
    if (e.type === 'task.updated') {
      const after = e.payload['after'];
      const intent =
        typeof after === 'object' && after !== null
          ? (after as { intent?: unknown }).intent
          : undefined;
      if (intent !== 'verify' && intent !== 'blocked' && intent !== 'done') return;
      const task = this.d.core().query.tasks.get({ id: e.entityId }).task;
      // In a driven tree only the outcome of the whole is news: done or blocked at the top.
      if ((task.parentId !== null || intent === 'verify') && this.quietTree(task.id)) return;
      void this.notify(
        'agent',
        `Task ${this.taskRef(task)} is now ${intent} (by ${actorLabel(e.actor)}).`,
      );
      return;
    }
    if (e.type === 'ask.created') {
      const ask = this.d.core().query.asks.get(e.entityId).ask;
      if (ask.routeTo !== 'captain') return;
      void this.notify(
        'agent',
        `Question ${shortId(ask.id)} from ${ask.author}${ask.taskId === null ? '' : ` on task ${shortId(ask.taskId)}`}: ${ask.body}\nAnswer it with \`capi ask answer ${shortId(ask.id)} --text "…"\`, or ask the person.`,
      );
    }
  }
}

/** Who created a task, as Captain reads it: the person, Captain itself, or a run. */
function creatorLabel(actor: string): string {
  if (actor === 'user') return 'the person, by hand';
  if (actor === 'captain') return 'you';
  return actorLabel(actor);
}

/** The last `max` bytes of a file, or null when it can't be read. */
async function readTail(
  path: string,
  max: number,
): Promise<{ text: string; truncated: boolean } | null> {
  try {
    const size = (await stat(path)).size;
    const from = Math.max(0, size - max);
    const fh = await open(path, 'r');
    try {
      const buf = Buffer.alloc(size - from);
      await fh.read(buf, 0, buf.length, from);
      return { text: buf.toString('utf8'), truncated: from > 0 };
    } finally {
      await fh.close();
    }
  } catch {
    return null;
  }
}

/** `run:r_<32 hex>` → `run r_1a2b3c4d`: the short form people and Captain use. */
function actorLabel(actor: string): string {
  return actor.startsWith('run:') ? `run ${shortId(actor.slice(4))}` : actor;
}

/** First message of a terminal session that took over an unfinished dock turn; '' for none. */
function resumeBrief(cut: readonly Pending[]): string {
  if (cut.length === 0) return '';
  const msgs = cut.map((p) => wireText(p.origin, p.text)).join('\n\n');
  return `[system] Your last turn was cut off when the person moved you into a terminal. Continue with what you were asked:\n\n${msgs}`;
}

function hours(ms: number): string {
  return ms >= 3_600_000
    ? `${String(Math.round(ms / 3_600_000))} h`
    : `${String(Math.round(ms / 1000))} s`;
}

/** Where Captain may write: drafts of long text (plan prose, comments) that capi reads from a file. */
export function draftsDir(home: string): string {
  return join(home, 'captain', 'drafts');
}

async function ensureDrafts(home: string): Promise<string> {
  const dir = draftsDir(home);
  await mkdir(dir, { recursive: true });
  return dir;
}

/**
 * Plan prose holds code fences and `$`, which dontAsk refuses in any Bash command line, heredocs
 * included (Mac mini 12/17: Captain could not write its prose). So Captain may use the Write tool,
 * in its drafts directory only; everything else it would write stays refused.
 */
export function captainDrafts(dir: string): Pick<RunPolicy, 'allowedTools' | 'allowRules'> {
  return {
    allowedTools: [...(CAPTAIN_POLICY.allowedTools ?? []), 'Write'],
    allowRules: [...(CAPTAIN_POLICY.allowRules ?? []), `Write(/${dir}/**)`, `Edit(/${dir}/**)`],
  };
}

function draftsPointer(dir: string): string {
  return `For long text (plan prose, a long comment reply), write a file in ${dir} with the Write tool (the only place you may write) and pass it with --prose-file / --body-file; never put code fences or $ in a Bash command line.`;
}

/**
 * Haiku Captain wrote 5 of 7 notes between commands in English to a person writing Chinese, with
 * the rule in its system prompt (Mac mini 12/17, #201). The person's own message carries it again,
 * after their words (the dock shows their text alone).
 */
export function languageNudge(text: string): string | undefined {
  return (text.match(/\p{Script=Han}/gu)?.length ?? 0) >= 2
    ? '(Captain: write every line of this turn in Chinese, the short notes between commands too. 这一轮所有文字都用中文。)'
    : undefined;
}
