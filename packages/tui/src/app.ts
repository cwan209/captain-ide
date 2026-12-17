import {
  CaptainError,
  decidableInCaptain,
  PLAN_REVIEW_SEND_BACK,
  type Credential,
  type Task,
  type TaskNode,
  TaskSchema,
} from '@captain/protocol';
import { z } from 'zod';
import { hitAt, type HitTarget } from './hits.ts';
import { type InputEvent, type Key, KeyParser, type Mouse } from './keys.ts';
import {
  type Data,
  type Link,
  type PlanDoc,
  leaderFor,
  linksOf,
  rootOf,
  runOf,
  subtree,
  topLevel,
  treeItems,
} from './model.ts';
import { diff, Grid } from './screen.ts';
import type { Store } from './store.ts';
import { type OpenTerminal, TermPane } from './termpane.ts';
import { layoutBoxes, listOrder } from './tree.ts';
import {
  type Archived,
  asksFor,
  cardAsk,
  currentTree,
  homeRoot,
  initialUi,
  type Menu,
  type MenuAction,
  nextNeedsYou,
  stepTree,
  openPlan,
  openTask,
  type Prompt,
  type Ui,
} from './ui.ts';
import { cleanNotice, notices, notifySequence, type Seen, seenOf } from './notify.ts';
import { rawLines } from './raw.ts';
import { EFFORTS, isUnder, MODELS, nextIn, removalOf, SIZES } from './planedit.ts';
import {
  drawArchived,
  drawHelp,
  drawHome,
  drawMenu,
  drawOutput,
  captainTerminal,
  focusId,
  drawTask,
  type Output,
  planDocRows,
  planDocWidth,
} from './views.ts';
import { type PlanRow, quoteFor } from './plancomments.ts';

/** The terminal the TUI runs in (the same shape `capi run attach` uses). */
export interface Screen {
  cols(): number;
  rows(): number;
  write(data: string): void;
  onData(fn: (chunk: Uint8Array) => void): () => void;
  onResize(fn: () => void): () => void;
  setRaw(on: boolean): void;
}

export interface AppDeps {
  screen: Screen;
  store: Store;
  openTerminal: OpenTerminal;
  terminalBase: {
    socketPath: string;
    buildHash: string;
    clientVersion: string;
    credential?: Credential | undefined;
  };
  openUrl: (url: string) => void;
  /** `^b :` runs a capi command in-process; returns its exit code and what it printed. */
  runCli?: (argv: string[]) => Promise<{ code: number; out: string }>;
  /** Background changes: bell plus an OSC 9 desktop notification, bell only, or nothing. */
  notify?: 'all' | 'bell' | 'off';
  /**
   * A system notification outside the terminal, for terminals that ignore OSC 9 (Terminal.app).
   * Called with `notify: 'all'` only.
   */
  desktopNotify?: (text: string) => void;
}

// Mouse: 1000 = clicks and wheel, 1006 = SGR coordinates (no 223-column limit).
// Autowrap off (?7l): when the outer terminal draws a character wider than we counted (Terminal.app
// with ambiguous-width-as-wide makes │ and ╯ two cells), the last column would wrap, and on the
// bottom row that scrolls the whole screen, leaving old frames stacked above the new one.
const ENTER = '\x1b[?1049h\x1b[?7l\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[?25l\x1b[H\x1b[2J';
const LEAVE = '\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?7h\x1b[?25h\x1b[0m\x1b[?1049l';
const DOUBLE_CLICK_MS = 400;
/** How long a lone ESC waits to see whether it starts a sequence. */
const ESC_WAIT_MS = 30;
const FRAME_MS = 16;
const FLASH_MS = 4000;

/**
 * `capi tui`: one process draws every pane into a cell grid and sends only what changed (§7 of the
 * TUI proposal). Returns when the person detaches (^b d); runs keep going in the daemon.
 */
export class App {
  readonly ui: Ui = initialUi();
  private readonly deps: AppDeps;
  private prev: Grid | null = null;
  private pane: TermPane | null = null;
  private readonly parser = new KeyParser();
  private escTimer: ReturnType<typeof setTimeout> | null = null;
  private frameTimer: ReturnType<typeof setTimeout> | null = null;
  private flashTimer: ReturnType<typeof setTimeout> | null = null;
  private done: ((code: number) => void) | null = null;
  private readonly offs: (() => void)[] = [];
  /** The last grid drawn; tests read it. */
  last: Grid | null = null;
  /**
   * The run whose terminal we hold taken over (§6.2): keys reach a pty only while it is, and the
   * daemon pauses automatic messages to it. A client going away does not hand it back, so we do.
   */
  private takenOver: string | null = null;
  /** The daemon has shown our takeover as on: from then, off on its side means it handed back. */
  private takeoverSeen = false;
  /** After ^b d nothing may draw again: a late event would re-attach a terminal and keep us alive. */
  private stopped = false;
  private lastClick: { key: string; at: number } | null = null;
  /** Node states and open asks as last seen, to notice what changed in the background. */
  private seen: Seen | null = null;
  /** Output of `^b :`, shown until a key. */
  output: Output | null = null;

  constructor(deps: AppDeps) {
    this.deps = deps;
  }

  get data(): Data {
    return this.deps.store.data;
  }

  run(): Promise<number> {
    const s = this.deps.screen;
    s.setRaw(true);
    s.write(ENTER);
    this.offs.push(
      s.onData((chunk) => {
        this.input(new TextDecoder().decode(chunk));
      }),
      s.onResize(() => {
        this.prev = null;
        this.schedule();
      }),
    );
    this.deps.store.onChange(() => {
      this.noticeChanges();
      this.refreshMenu();
      this.schedule();
    });
    this.render();
    return new Promise((resolve) => {
      this.done = resolve;
    });
  }

  private quit(): void {
    if (this.stopped) return;
    this.syncTakeover(null);
    this.stopped = true;
    for (const off of this.offs) off();
    for (const t of [this.escTimer, this.frameTimer, this.flashTimer]) if (t) clearTimeout(t);
    this.pane?.close();
    this.pane = null;
    this.deps.store.stop();
    this.deps.screen.write(LEAVE);
    this.deps.screen.setRaw(false);
    this.done?.(0);
  }

  schedule(): void {
    if (this.frameTimer !== null || this.stopped) return;
    this.frameTimer = setTimeout(() => {
      this.frameTimer = null;
      this.render();
    }, FRAME_MS);
  }

  render(): void {
    if (this.stopped) return;
    const g = new Grid(this.deps.screen.cols(), this.deps.screen.rows());
    const d = this.data;
    if (
      this.ui.screen.kind === 'task' &&
      !d.nodes.some((n) => this.ui.screen.kind === 'task' && n.id === this.ui.screen.rootId) &&
      d.nodes.length > 0
    ) {
      // The task was deleted or archived under us.
      this.ui.screen = { kind: 'home' };
    }
    // Looking at a finished task clears its 🔵. Home draws the selected task's tree whatever has
    // the focus, so typing to Captain beside a tree that just finished counts as looking at it.
    const looking = this.lookingAt();
    if (looking !== null) this.ui.unseen.delete(looking);
    const tree = currentTree(d, this.ui);
    if (tree) {
      if (tree.sel) {
        this.deps.store.watchCode(tree.sel.id);
        // Another node means other rows: start the Links cursor at the top again.
        if (this.lastFocus !== tree.sel.id) this.ui.linkIdx = 0;
        this.lastFocus = tree.sel.id;
      }
      // The selected node's diff first, then the rest of the tree's, so moving is instant.
      this.deps.store.prefetchCode(tree.nodes.map((n) => n.id));
      for (const n of tree.nodes) this.deps.store.watchLinks(n.id);
      for (const l of linksOf(d, tree.nodes))
        if (l.group === 'PR' && l.url) this.deps.store.watchPr(l.url);
    }
    if (this.ui.screen.kind === 'home') {
      const frame = drawHome(g, d, this.ui, this.pane);
      this.setPane(captainTerminal(d) ? d.captain.runId : null, frame.termArea);
      if (this.pane && frame.termArea) {
        const again = new Grid(g.cols, g.rows);
        drawHome(again, d, this.ui, this.pane);
        this.overlays(again);
        this.flush(again);
        return;
      }
    } else {
      const sel = tree?.sel ?? null;
      const run = sel ? runOf(d, sel) : null;
      // Draw once to learn where the terminal goes, attach or resize, then draw with its screen.
      // The plan review card counts open comments too, so a draft tree loads them on tab 1 as well.
      if (tree && (this.ui.taskTab === 'plan' || tree.nodes[0]?.phase === 'draft'))
        this.deps.store.watchPlan(tree.rootId);
      // The daemon hands a run back once a dialog only the terminal could answer is answered
      // (#205). Keys would then reach nobody, so leave the terminal too, without a second hand-back.
      if (this.takenOver !== null && run?.id === this.takenOver) {
        if (run.takenOver) this.takeoverSeen = true;
        else if (this.takeoverSeen) {
          this.takenOver = null;
          this.takeoverSeen = false;
          if (this.ui.taskFocus === 'term') this.ui.taskFocus = 'tree';
          this.flash('对话框已答，终端已交还');
        }
      }
      const frame = drawTask(g, d, this.ui, this.pane);
      // The plan tab has no terminal: let go of the run's pty while it shows.
      const live = this.ui.taskTab === 'task' && run?.endedAt === null ? run.id : null;
      this.setPane(live, frame.termArea);
      if (this.pendingTakeover) {
        this.pendingTakeover = false;
        if (this.pane) this.ui.taskFocus = 'term';
      }
      if (this.pane && frame.termArea) {
        const again = new Grid(g.cols, g.rows);
        drawTask(again, d, this.ui, this.pane);
        this.overlays(again);
        this.flush(again);
        return;
      }
    }
    this.overlays(g);
    this.flush(g);
  }

  private overlays(g: Grid): void {
    drawMenu(g, this.ui);
    if (this.ui.archived) drawArchived(g, this.ui.archived);
    if (this.output) drawOutput(g, this.output);
    if (this.ui.help) drawHelp(g);
  }

  /** Take over the focused terminal's run, and hand back the one we held before, if any. */
  private syncTakeover(want: string | null): void {
    if (want === this.takenOver) return;
    const prev = this.takenOver;
    this.takenOver = want;
    this.takeoverSeen = false;
    const store = this.deps.store;
    if (prev !== null)
      void store.call('run.takeover', { id: prev, on: false }).catch(() => undefined);
    if (want !== null)
      void store.call('run.takeover', { id: want, on: true }).catch((e: unknown) => {
        this.takenOver = null;
        this.ui.taskFocus = 'tree';
        this.flash(`没能接管终端：${e instanceof Error ? e.message : String(e)}`, true);
      });
  }

  private flush(g: Grid): void {
    this.syncTakeover(
      this.ui.screen.kind === 'task' && this.ui.taskFocus === 'term' && this.pane
        ? this.pane.runId
        : null,
    );
    this.deps.screen.write(diff(this.prev, g));
    this.prev = g;
    this.last = g;
  }

  private setPane(runId: string | null, area: { w: number; h: number } | null): void {
    if (runId === null || area === null) {
      if (this.pane) {
        this.pane.close();
        this.pane = null;
        if (this.ui.taskFocus === 'term') this.ui.taskFocus = 'tree';
      }
      return;
    }
    if (this.pane?.runId === runId) {
      this.pane.resize(area.w, area.h);
      return;
    }
    this.pane?.close();
    this.pane = new TermPane(
      runId,
      { cols: area.w, rows: area.h },
      this.deps.terminalBase,
      this.deps.openTerminal,
      () => {
        this.schedule();
      },
    );
  }

  /**
   * A permission only the agent's own dialog can answer: y or n takes over its terminal, where the
   * dialog is, instead of a decision that would fail with "no longer waiting".
   */
  private toDialog(): void {
    if (!this.pane) {
      this.flash('这个 run 没有可接管的终端', true);
      return;
    }
    this.ui.taskFocus = 'term';
    this.flash('已接管终端：在对话框里选 Yes 或 No');
  }

  flash(text: string, error = false): void {
    this.ui.flash = { text, error };
    if (this.flashTimer) clearTimeout(this.flashTimer);
    this.flashTimer = setTimeout(() => {
      this.ui.flash = null;
      this.schedule();
    }, FLASH_MS);
    this.schedule();
  }

  /** ^b r: what Captain actually did (tool calls, results), newest at the bottom. */
  private async openRaw(): Promise<void> {
    try {
      const r = await this.deps.store.call('captain.raw', { limit: 400 });
      // Starts at the end: the latest events are what it is opened for (drawOutput clamps).
      this.output = {
        title: `captain 原始事件${r.truncated ? '（只显示最近的）' : ''}`,
        text: rawLines(r.events),
        top: Number.MAX_SAFE_INTEGER,
      };
    } catch (e) {
      this.flash(e instanceof Error ? e.message : String(e), true);
    }
    this.schedule();
  }

  /**
   * ^b t: Captain's chat ↔ its real Claude Code terminal, like Ctrl+` in the web app. The daemon
   * stops the headless session and resumes the same one in a pty (and back), so nothing is lost.
   */
  private toggleCaptainTerminal(): void {
    const on = this.data.captain.mode !== 'terminal';
    this.ui.screen = { kind: 'home' };
    this.ui.homeFocus = 'chat';
    this.flash(on ? 'captain 切到终端…' : 'captain 回到聊天…');
    void this.act(
      () => this.deps.store.call('captain.terminal', { on }),
      on ? 'captain 在终端里了（^b t 回聊天）' : 'captain 回到聊天',
    );
  }

  /** Bell and desktop notification for background changes; 🔵 for finished tasks not looked at. */
  /** The top-level task whose tree is on screen: the task page's, or Home's selected one. */
  private lookingAt(): string | null {
    if (this.ui.screen.kind === 'task') return this.ui.screen.rootId;
    return homeRoot(this.data, this.ui)?.id ?? null;
  }

  private noticeChanges(): void {
    const d = this.data;
    if (!d.loaded) return;
    const prev = this.seen;
    this.seen = seenOf(d);
    if (prev === null || this.stopped) return;
    const list = notices(prev, d);
    const looking = this.lookingAt();
    for (const n of list)
      if (n.finishedRoot !== undefined && n.finishedRoot !== looking)
        this.ui.unseen.add(n.finishedRoot);
    const mode = this.deps.notify ?? 'all';
    const first = list[0];
    if (mode === 'off' || first === undefined) return;
    const text =
      list.length === 1 ? first.text : `${first.text}（还有 ${String(list.length - 1)} 件）`;
    this.deps.screen.write(notifySequence(text, mode));
    if (mode === 'all') this.deps.desktopNotify?.(cleanNotice(text));
  }

  // --- input -------------------------------------------------------------------------------------

  input(text: string): void {
    if (this.escTimer) clearTimeout(this.escTimer);
    for (const ev of this.parser.push(text)) this.handle(ev);
    if (this.parser.pending) {
      this.escTimer = setTimeout(() => {
        for (const ev of this.parser.flush()) this.handle(ev);
        this.schedule();
      }, ESC_WAIT_MS);
    }
    this.schedule();
  }

  private handle(ev: InputEvent): void {
    const ui = this.ui;
    if (ev.type === 'mouse') {
      ui.prefix = false;
      this.mouse(ev.mouse);
      return;
    }
    if (ui.help) {
      ui.help = false;
      return;
    }
    if (this.output) {
      if (ev.type === 'key') this.outputKey(ev.key);
      return;
    }
    if (ui.menu) {
      if (ev.type === 'key') this.menuKey(ev.key);
      return;
    }
    if (ui.archived && !ui.prefix && !(ev.type === 'key' && ev.key.ctrl && ev.key.name === 'b')) {
      if (ev.type === 'key') this.archivedKey(ev.key);
      return;
    }
    if (ui.prompt && !ui.prefix) {
      if (ev.type === 'paste') ui.prompt.text += ev.text.replace(/\r?\n/g, ' ');
      else this.promptKey(ev.key);
      return;
    }
    if (ui.scrollMode && !(ev.type === 'key' && ev.key.ctrl && ev.key.name === 'b')) {
      if (ev.type === 'key') this.scrollKey(ev.key);
      return;
    }
    if (ev.type === 'key' && ev.key.ctrl && ev.key.name === 'b' && !ui.prefix) {
      ui.prefix = true;
      return;
    }
    if (ui.prefix) {
      ui.prefix = false;
      if (ev.type === 'key') this.prefixed(ev.key);
      return;
    }
    if (this.termFocused()) {
      if (ev.type === 'paste') this.pane?.paste(ev.text);
      else this.pane?.key(ev.key.raw);
      return;
    }
    if (ev.type === 'paste') {
      // Line breaks survive a paste into the messages (the prompt and command line stay one line).
      this.typeText(ev.text.replace(/\r\n?/g, '\n'));
      return;
    }
    if (this.editing()) {
      this.editKey(ev.key);
      return;
    }
    if (ui.screen.kind === 'home') this.homeKey(ev.key);
    else this.taskKey(ev.key);
  }

  private termFocused(): boolean {
    if (this.pane === null) return false;
    if (this.ui.screen.kind === 'home')
      return this.ui.homeFocus === 'chat' && this.pane.runId === this.data.captain.runId;
    return this.ui.taskFocus === 'term';
  }

  private editing(): boolean {
    const ui = this.ui;
    return (
      ui.inline !== null ||
      ui.reply !== null ||
      (ui.screen.kind === 'home' && ui.homeFocus === 'chat' && !captainTerminal(this.data))
    );
  }

  private prefixed(k: Key): void {
    const ui = this.ui;
    const d = this.data;
    const tops = topLevel(d);
    if (k.ctrl && k.name === 'b') {
      if (this.termFocused()) this.pane?.key('\x02');
      return;
    }
    if (/^[0-9]$/.test(k.name)) {
      const n = Number(k.name);
      if (n === 0) {
        ui.screen = { kind: 'home' };
        return;
      }
      const t = tops[n - 1];
      if (t) openTask(d, ui, ui.treeSel.get(t.id) ?? t.id);
      else this.flash(`没有第 ${n} 个主任务`, true);
      return;
    }
    switch (k.name) {
      case 'd':
        this.quit();
        return;
      case 'a':
        nextNeedsYou(d, ui);
        return;
      case 'C':
        ui.screen = { kind: 'home' };
        ui.homeFocus = 'chat';
        return;
      case 't':
        this.toggleCaptainTerminal();
        return;
      case 'r':
        void this.openRaw();
        return;
      case 'n':
      case 'p': {
        const cur = ui.screen.kind === 'task' ? ui.screen.rootId : homeRoot(d, ui)?.id;
        const i = tops.findIndex((t) => t.id === cur);
        const t = tops[(i + (k.name === 'n' ? 1 : tops.length - 1)) % Math.max(1, tops.length)];
        if (t) openTask(d, ui, ui.treeSel.get(t.id) ?? t.id);
        return;
      }
      case 'z':
        if (ui.screen.kind === 'task') {
          ui.zoom = !ui.zoom;
          if (ui.zoom && this.pane) ui.taskFocus = 'term';
        }
        return;
      case 'o':
      case 'left':
      case 'right':
        // Home with Captain's terminal: keys go into it, so this is the way out of it.
        if (ui.screen.kind === 'home' && captainTerminal(d)) {
          ui.homeFocus = ui.homeFocus === 'chat' ? 'tasks' : 'chat';
          return;
        }
        if (ui.screen.kind === 'task') {
          ui.taskFocus = ui.taskFocus === 'term' ? 'tree' : this.pane ? 'term' : 'tree';
          if (ui.taskFocus === 'tree') ui.zoom = false;
        }
        return;
      case '?':
        ui.help = true;
        return;
      case 'c':
        ui.prompt = { kind: 'new', label: '新主任务', text: '' };
        return;
      case ',': {
        const t = this.currentTop();
        if (!t) return;
        ui.prompt = {
          kind: 'rename',
          label: '改名',
          text: t.title,
          taskId: t.id,
          version: t.version,
        };
        return;
      }
      case '&': {
        const t = this.currentTop();
        if (!t) return;
        if (this.archiveArmed !== t.id) {
          this.archiveArmed = t.id;
          this.flash(
            `再按一次 ^b &，归档「${t.title}」（会停掉它的 run，可以 capi task unarchive 找回）`,
          );
          return;
        }
        this.archiveArmed = null;
        ui.screen = { kind: 'home' };
        void this.act(
          () => this.deps.store.call('task.archive', { id: t.id, stopRuns: true }),
          `已归档「${t.title}」`,
        );
        return;
      }
      case '[':
        if (ui.screen.kind === 'task' && this.pane) {
          ui.scrollMode = true;
          this.flash('回看：k/j 一行，u/d 半屏，g/G 顶/底，q 退出');
        } else this.flash('先在任务页选一个有终端的节点', true);
        return;
      case ':':
        ui.prompt = { kind: 'command', label: 'capi', text: '' };
        return;
      case 'B':
        void this.openInBrowser();
        return;
      case 'h':
        void this.openArchived();
        return;
      default:
        this.flash(`^b ${k.name} 没有绑定，^b ? 看键位`, true);
    }
  }

  private moveTree(k: Key): boolean {
    const d = this.data;
    const tree = currentTree(d, this.ui);
    if (!tree?.sel) return false;
    const items = treeItems(d, tree.nodes, false);
    const order =
      this.ui.treeMode === 'list'
        ? listOrder(items).map((x) => x.item.id)
        : layoutBoxes(items, { compact: true, maxBoxWidth: 26 }).order;
    const i = order.indexOf(tree.sel.id);
    let next: string | undefined;
    switch (k.name) {
      case 'j':
      case 'down':
        next = order[Math.min(order.length - 1, i + 1)];
        break;
      case 'k':
      case 'up':
        next = order[Math.max(0, i - 1)];
        break;
      case 'h':
      case 'left':
        next = tree.sel.parentId ?? undefined;
        break;
      case 'l':
      case 'right':
        next = tree.nodes.find((n) => n.parentId === tree.sel?.id)?.id;
        break;
      default:
        return false;
    }
    if (next !== undefined && tree.nodes.some((n) => n.id === next))
      this.ui.treeSel.set(tree.rootId, next);
    return true;
  }

  private homeKey(k: Key): void {
    const ui = this.ui;
    const d = this.data;
    // With no tasks the tree and links panels are not drawn: tab must not land on them.
    const order =
      d.loaded && topLevel(d).length === 0
        ? (['needs', 'tasks', 'chat'] as const)
        : (['needs', 'tasks', 'tree', 'links', 'chat'] as const);
    if (k.name === 'tab') {
      const i = (order as readonly string[]).indexOf(ui.homeFocus);
      ui.homeFocus = order[(i + (k.shift ? order.length - 1 : 1)) % order.length] ?? 'tasks';
      return;
    }
    if (k.name === ']') {
      nextNeedsYou(d, ui);
      return;
    }
    if (k.name !== 'y') this.approveArmed = null;
    if (k.name === 'm' && (ui.homeFocus === 'tasks' || ui.homeFocus === 'tree')) {
      this.menuForSelection();
      return;
    }
    // ^b c's hint says "y to approve" and leaves you on home (Mac mini 12/17: y did nothing here).
    if (k.name === 'y' && (ui.homeFocus === 'tasks' || ui.homeFocus === 'tree')) {
      this.approveFromPlan();
      return;
    }
    if (ui.homeFocus === 'tasks' || ui.homeFocus === 'tree') {
      const node = ui.homeFocus === 'tasks' ? homeRoot(d, ui) : (currentTree(d, ui)?.sel ?? null);
      if (this.planKey(k, node)) return;
    }
    if (k.name === '}' || k.name === '{') {
      stepTree(d, ui, k.name === '}' ? 1 : -1);
      return;
    }
    if (k.name === 'c') {
      ui.homeFocus = 'chat';
      return;
    }
    if (k.name === 'v') {
      ui.treeMode = ui.treeMode === 'boxes' ? 'list' : 'boxes';
      return;
    }
    // Nothing to select yet (no tasks): the arrows scroll the chat, the only thing on screen.
    if (
      d.loaded &&
      topLevel(d).length === 0 &&
      ui.homeFocus !== 'needs' &&
      (k.name === 'up' || k.name === 'down' || k.name === 'k' || k.name === 'j')
    ) {
      ui.chatBack = Math.max(0, ui.chatBack + (k.name === 'up' || k.name === 'k' ? 1 : -1));
      return;
    }
    switch (ui.homeFocus) {
      case 'needs': {
        if (k.name === 'j' || k.name === 'down')
          ui.needsIdx = Math.min(d.asks.length - 1, ui.needsIdx + 1);
        else if (k.name === 'k' || k.name === 'up') ui.needsIdx = Math.max(0, ui.needsIdx - 1);
        else if (k.name === 'enter') {
          const a = d.asks[ui.needsIdx];
          if (a?.taskId) openTask(d, ui, a.taskId);
          else if (a) ui.homeFocus = 'chat';
        }
        return;
      }
      case 'tasks': {
        const tops = topLevel(d);
        const i = tops.findIndex((t) => t.id === homeRoot(d, ui)?.id);
        if (k.name === 'j' || k.name === 'down')
          ui.homeTask = tops[Math.min(tops.length - 1, i + 1)]?.id ?? null;
        else if (k.name === 'k' || k.name === 'up')
          ui.homeTask = tops[Math.max(0, i - 1)]?.id ?? null;
        else if (k.name === 'enter' || k.name === 'l' || k.name === 'right') {
          const t = tops[i];
          if (t) openTask(d, ui, ui.treeSel.get(t.id) ?? t.id);
        } else if (k.name === 'i') {
          const t = tops[i];
          if (t) {
            ui.homeFocus = 'tree';
            ui.treeSel.set(t.id, ui.treeSel.get(t.id) ?? t.id);
            ui.inline = { nodeId: ui.treeSel.get(t.id) ?? t.id, text: '' };
          }
        }
        return;
      }
      case 'tree': {
        if (this.moveTree(k)) return;
        const sel = currentTree(d, ui)?.sel;
        if (!sel) return;
        if (k.name === 'enter') openTask(d, ui, sel.id);
        else if (k.name === 'i') ui.inline = { nodeId: sel.id, text: '' };
        else if (k.name === 't') this.verify(sel);
        return;
      }
      case 'links':
        this.linksKey(k, homeRoot(d, ui));
        return;
      case 'chat':
        return;
    }
  }

  private taskKey(k: Key): void {
    const ui = this.ui;
    const d = this.data;
    if (ui.screen.kind === 'task' && (k.name === '1' || k.name === '2')) {
      if (k.name === '2') openPlan(d, ui, ui.screen.rootId);
      else ui.taskTab = 'task';
      return;
    }
    if (ui.taskTab === 'plan') {
      this.planTabKey(k);
      return;
    }
    if (k.name === 'tab') {
      ui.taskFocus = ui.taskFocus === 'links' ? 'tree' : 'links';
      return;
    }
    if (k.name === ']') {
      nextNeedsYou(d, ui);
      return;
    }
    if (k.name === '}' || k.name === '{') {
      stepTree(d, ui, k.name === '}' ? 1 : -1);
      return;
    }
    if (k.name === 'v') {
      ui.treeMode = ui.treeMode === 'boxes' ? 'list' : 'boxes';
      return;
    }
    if (k.name === 'm' && ui.taskFocus === 'tree') {
      this.menuForSelection();
      return;
    }
    if (k.name === 'escape' && ui.taskFocus === 'links') {
      ui.taskFocus = 'tree';
      return;
    }
    const tree = currentTree(d, ui);
    if (ui.taskFocus === 'links') {
      this.linksKey(k, tree?.nodes[0] ?? null);
      return;
    }
    // A second p (or y) confirms only when nothing else was pressed in between.
    if (k.name !== 'p') this.planArmed = null;
    if (k.name !== 'y') this.approveArmed = null;
    if (this.moveTree(k)) return;
    const sel = tree?.sel;
    if (!sel) return;
    if (this.planKey(k, sel)) return;
    const ask = cardAsk(d, sel.id, ui);
    switch (k.name) {
      case 'enter':
        if (this.pane) ui.taskFocus = 'term';
        else this.flash('这个节点还没有 run');
        return;
      case 'i':
        ui.inline = { nodeId: sel.id, text: '' };
        return;
      case 't':
        this.verify(sel);
        return;
      case 'y':
        if (ask?.kind === 'plan_review') this.approvePlan(ask.taskId);
        else if (ask?.kind === 'permission' && !decidableInCaptain(ask)) this.toDialog();
        else if (ask?.kind === 'permission')
          void this.act(
            () => this.deps.store.call('ask.decide', { id: ask.id, decision: 'allow' }),
            '已允许',
          );
        // A draft the person made has no review card until Captain submits it, and ^b c makes
        // drafts: y here approves like y y on the plan tab, so the card is not the only way in.
        else if (ask === undefined) this.approveFromPlan();
        return;
      case 'n':
        if (ask?.kind === 'permission' && !decidableInCaptain(ask)) this.toDialog();
        else if (ask?.kind === 'permission') ui.reply = { askId: ask.id, kind: 'deny', text: '' };
        else if (ask?.kind === 'plan_review') {
          // A plan the person drafted has no Captain to send it back to.
          if (ask.body.includes(PLAN_REVIEW_SEND_BACK))
            ui.reply = { askId: ask.id, kind: 'sendback', text: '' };
          else this.flash('这是你自己拆的计划：y 批准，或按 2 去 plan 页评论');
        }
        return;
      case 'r':
        if (ask) {
          // No leader above: the card offers no r, so the key does nothing (#194).
          const leader = leaderFor(d, sel);
          if (leader !== null)
            void this.act(
              () =>
                this.deps.store.call('ask.route', {
                  id: ask.id,
                  routeTo: `leader:${leader}`,
                } as never),
              '已转给 leader',
            );
        }
        return;
      case 'a':
        if (ask && ask.kind !== 'permission' && ask.kind !== 'plan_review')
          ui.reply = { askId: ask.id, kind: 'answer', text: '' };
        return;
      case 'e':
        // Kept per ask, so the next card starts folded again.
        if (ask) ui.askExpanded = ui.askExpanded === ask.id ? null : ask.id;
        return;
      case 'x':
        if (ask && ask.kind !== 'permission')
          void this.act(() => this.deps.store.call('ask.dismiss', { id: ask.id }), '已不处理');
        return;
      case 'p':
        this.pickOption(sel);
        return;
      case 'K':
        this.checkPlan(sel);
        return;
    }
  }

  // --- plan tab (#162) ---------------------------------------------------------------------------

  private planTabKey(k: Key): void {
    const ui = this.ui;
    const d = this.data;
    if (k.name !== 'y') this.approveArmed = null;
    if (k.name === 'tab') {
      ui.planFocus = ui.planFocus === 'md' ? 'tree' : 'md';
      return;
    }
    if (k.name === 'escape' && ui.planSel !== null) {
      ui.planSel = null;
      return;
    }
    if (k.name === 'escape' && !ui.mark) {
      ui.taskTab = 'task';
      return;
    }
    if (k.name === 'y') {
      this.approveFromPlan();
      return;
    }
    if (k.name === ']') {
      nextNeedsYou(d, ui);
      return;
    }
    if (k.name === 'K') {
      // The plan tab is where a split gets reviewed, so K works from either pane (#194).
      const screen = ui.screen;
      const sel =
        currentTree(d, ui)?.sel ??
        (screen.kind === 'task' ? d.nodes.find((n) => n.id === screen.rootId) : undefined);
      if (sel) this.checkPlan(sel);
      return;
    }
    if (ui.planFocus === 'md') {
      this.planDocKey(k);
      return;
    }
    if (k.name === 'v') {
      ui.treeMode = ui.treeMode === 'boxes' ? 'list' : 'boxes';
      return;
    }
    if (k.name === 'c') {
      const sel = currentTree(d, ui)?.sel;
      if (sel)
        ui.prompt = {
          kind: 'comment',
          label: `评论「${sel.title}」这个节点`,
          text: '',
          comment: { taskId: sel.id, field: 'node' },
        };
      return;
    }
    if (k.name === 'm') {
      this.menuForSelection();
      return;
    }
    if (this.moveTree(k)) return;
    this.planKey(k, currentTree(d, ui)?.sel ?? null);
  }

  /** The plan document's rows as drawn now, and the tree they belong to. */
  private planDoc(): { rows: PlanRow[]; doc: PlanDoc; rootId: string } | null {
    const ui = this.ui;
    if (ui.screen.kind !== 'task') return null;
    const doc = this.data.plans.get(ui.screen.rootId);
    if (!doc) return null;
    const width = planDocWidth(this.deps.screen.cols());
    return {
      rows: planDocRows(this.data, ui, doc, ui.screen.rootId, width),
      doc,
      rootId: ui.screen.rootId,
    };
  }

  /**
   * Keys on PLAN.md (#162, #164): a row cursor (j/k, space, g/G), `s` source, `v` starts a line
   * selection, `c` comments on it (or on the cursor's line), `r` replies to the thread under the
   * cursor, `x` resolves or reopens it.
   */
  private planDocKey(k: Key): void {
    const ui = this.ui;
    const view = this.planDoc();
    const page = Math.max(1, this.deps.screen.rows() - 6);
    const by: Record<string, number> = {
      j: 1,
      down: 1,
      k: -1,
      up: -1,
      space: page,
      pagedown: page,
      pageup: -page,
    };
    const step = by[k.name];
    if (step !== undefined) {
      ui.planCursor = Math.max(0, ui.planCursor + step);
      // A page key turns the page, not only the cursor: the view is clamped when drawn.
      if (Math.abs(step) > 1) ui.planScroll = Math.max(0, ui.planScroll + step);
      return;
    }
    switch (k.name) {
      case 'g':
      case 'home':
        ui.planCursor = 0;
        return;
      case 'G':
      case 'end':
        ui.planCursor = Number.MAX_SAFE_INTEGER;
        return;
      case 's':
        ui.planSource = !ui.planSource;
        ui.planCursor = 0;
        ui.planScroll = 0;
        ui.planSel = null;
        return;
      case 'v':
        ui.planSel = ui.planSel === null ? ui.planCursor : null;
        return;
    }
    if (!view) return;
    const at = view.rows[ui.planCursor];
    if (k.name === 'c') {
      const lo = Math.min(ui.planSel ?? ui.planCursor, ui.planCursor);
      const hi = Math.max(ui.planSel ?? ui.planCursor, ui.planCursor);
      const src = view.rows.slice(lo, hi + 1).flatMap((r) => (r.kind === 'md' ? [r.src] : []));
      const from = Math.min(...src);
      const to = Math.max(...src);
      const q = src.length === 0 ? null : quoteFor(this.data, view.doc, from, to);
      if (!q) {
        this.flash('这一行不是计划里可以评论的文字（标题、brief、完成条件、计划正文才行）', true);
        return;
      }
      ui.prompt = {
        kind: 'comment',
        label: `评论「${firstWords(q.quote)}」`,
        text: '',
        comment: q,
      };
      ui.planSel = null;
      return;
    }
    // r / x act on the thread under the cursor, or the first one on the cursor's line.
    const thread =
      at?.kind === 'comment'
        ? at.thread
        : at?.kind === 'md'
          ? view.rows.find(
              (r, i): r is Extract<PlanRow, { kind: 'comment' }> =>
                i > ui.planCursor && r.kind === 'comment' && r.tone !== 'orphan',
            )?.thread
          : undefined;
    if (k.name === 'r' || k.name === 'x') {
      if (!thread || (at?.kind === 'md' && !at.commented)) {
        this.flash('把光标移到一条评论上再按 r 回复 / x 解决', true);
        return;
      }
      if (k.name === 'r')
        ui.prompt = { kind: 'reply', label: '回复这条评论', text: '', threadId: thread.id };
      else if (thread.state === 'resolved')
        void this.act(
          () => this.deps.store.call('comment.reopen', { threadId: thread.id }),
          '已重新打开',
        );
      else
        void this.act(
          () => this.deps.store.call('comment.resolve', { threadId: thread.id }),
          '已解决',
        );
    }
  }

  /**
   * `y` twice on the plan tab: approve the tree's draft part as it stands. Twice, because unlike the
   * review card nothing on this page asked for a decision.
   */
  private approveFromPlan(): void {
    const root = currentTree(this.data, this.ui)?.nodes[0];
    if (!root) return;
    if (!subtree(this.data, root.id).some((n) => n.phase === 'draft' && n.archivedAt === null)) {
      this.flash('这棵树没有草稿要批准', true);
      return;
    }
    if (this.approveArmed !== root.id) {
      this.approveArmed = root.id;
      // Mac mini 12/17: five open comments were approved over without a word.
      const open = (this.data.comments.get(root.id) ?? []).filter((t) => t.state !== 'resolved');
      this.flash(
        open.length > 0
          ? `还有 ${String(open.length)} 条评论没解决。再按一次 y 照样批准「${root.title}」的计划`
          : `再按一次 y 批准「${root.title}」的计划，开始按计划跑`,
        open.length > 0,
      );
      return;
    }
    this.approveArmed = null;
    this.approvePlan(root.id);
  }

  // --- plan tree editing (#163) ------------------------------------------------------------------

  /**
   * The keys that edit the plan in place on a tree node: `o` model, `E` effort, `s` size (each steps
   * to the next value), `+` add a child, `d` remove the subtree (twice), `M` re-parent and `b` blocks
   * (mark, then the same key on the target), Esc drops a mark. True when the key was one of them.
   */
  private planKey(k: Key, node: TaskNode | null): boolean {
    // A second d confirms only when nothing else was pressed in between.
    if (k.name !== 'd') this.removeArmed = null;
    if (k.name === 'escape' && this.ui.mark) {
      this.ui.mark = null;
      this.flash('已取消标记');
      return true;
    }
    if (!['o', 'E', 's', '+', 'd', 'M', 'b'].includes(k.name)) return false;
    if (!node) {
      this.flash('先选一个任务', true);
      return true;
    }
    switch (k.name) {
      case 'o':
        this.cycle(node, 'model', MODELS);
        break;
      case 'E':
        this.cycle(node, 'effort', EFFORTS);
        break;
      case 's':
        this.cycle(node, 'size', SIZES);
        break;
      case '+':
        this.taskAction('child', node.id);
        break;
      case 'd':
        void this.removeSubtree(node);
        break;
      case 'M':
        this.markOrMove(node);
        break;
      case 'b':
        this.markOrBlock(node);
        break;
    }
    return true;
  }

  /** The node as last written by this TUI, when that is newer than the tree it has drawn. */
  private latest(node: TaskNode): Pick<Task, 'version' | 'model' | 'effort' | 'size'> {
    const mine = this.written.get(node.id);
    return mine !== undefined && mine.version > node.version ? mine : node;
  }

  /** Step a plan-time field. Uses the version this TUI just wrote, so quick presses don't conflict. */
  private cycle(
    node: TaskNode,
    field: 'model' | 'effort' | 'size',
    values: readonly string[],
  ): void {
    // Presses queue: each one steps from what the one before it wrote, not from the screen.
    this.edits = this.edits.then(() => {
      const cur = this.latest(node);
      const next = nextIn(values, cur[field]);
      const name = { model: '模型', effort: 'effort', size: '大小' }[field];
      const patch =
        field === 'size'
          ? { size: next === null ? null : (SIZES.find((x) => x === next) ?? null) }
          : { [field]: next };
      return this.edit(
        () =>
          this.deps.store.call('task.update', {
            id: node.id,
            expectVersion: cur.version,
            patch,
          }),
        `「${node.title}」${name} → ${next ?? '默认'}`,
      );
    });
  }

  /** Every CAS write here: remember what was written; on a conflict, reload and say so. */
  private async edit(fn: () => Promise<unknown>, ok: string, verb = '改不了'): Promise<void> {
    try {
      const r = await fn();
      const task = TASK_RESULT.safeParse(r);
      if (task.success) this.written.set(task.data.task.id, task.data.task);
      this.flash(ok);
    } catch (e) {
      if (e instanceof CaptainError && e.code === 'conflict') {
        this.written.clear();
        await this.deps.store.reload().catch(() => undefined);
        this.flash('这个节点刚被别处改过，已刷新成最新的，再按一次', true);
        return;
      }
      // Mac mini 12/17: a refused move showed the daemon's English text with raw ids.
      this.flash(depRefusal(e, verb), true);
    }
  }

  /**
   * `d` twice: a plan still being written goes for good (task.delete); anything approved or ever
   * run is archived instead, so its history stays (^b h restores it).
   */
  private async removeSubtree(node: TaskNode): Promise<void> {
    const d = this.data;
    const sub = subtree(d, node.id);
    const runs = [...d.runs.values()];
    const how = removalOf(sub, (id) => runs.some((r) => r.taskId === id));
    const key = `${how}:${node.id}`;
    const kids = sub.length - 1;
    const what = `「${node.title}」${kids > 0 ? `和下面 ${String(kids)} 个子任务` : ''}`;
    if (this.removeArmed !== key) {
      this.removeArmed = key;
      this.flash(
        how === 'delete'
          ? `再按一次 d 删掉${what}（草稿，不能恢复）`
          : `再按一次 d 归档${what}（已批准或跑过，^b h 能恢复）`,
        true,
      );
      return;
    }
    this.removeArmed = null;
    if (this.ui.mark && sub.some((n) => n.id === this.ui.mark?.id)) this.ui.mark = null;
    if (how === 'delete') {
      await this.act(async () => {
        await this.deps.store.call('task.delete', { id: node.id }, { confirmed: true });
        if (node.parentId === null) this.ui.screen = { kind: 'home' };
      }, `已删掉${what}`);
      return;
    }
    await this.act(async () => {
      await this.deps.store.call('task.archive', { id: node.id, stopRuns: true });
      if (node.parentId === null) this.ui.screen = { kind: 'home' };
    }, `已归档${what}（^b h 能恢复）`);
  }

  /** `M`: mark a node, then `M` on its new parent. No drag in a terminal (TUI.md §3). */
  private markOrMove(node: TaskNode): void {
    const ui = this.ui;
    const mark = ui.mark;
    if (mark?.kind !== 'move') {
      ui.mark = { kind: 'move', id: node.id };
      this.flash(`📌 已标记「${node.title}」：选新的上级再按 M，esc 取消`);
      return;
    }
    if (mark.id === node.id) {
      ui.mark = null;
      this.flash('已取消标记');
      return;
    }
    const moving = this.data.nodes.find((n) => n.id === mark.id);
    if (!moving) {
      ui.mark = null;
      return;
    }
    if (isUnder(this.data.nodes, node.id, moving.id)) {
      this.flash(`不能把「${moving.title}」移到它自己下面`, true);
      return;
    }
    if (moving.parentId === node.id) {
      this.flash(`「${moving.title}」已经在「${node.title}」下面了`, true);
      return;
    }
    ui.mark = null;
    void this.edit(
      () =>
        this.deps.store.call('task.move', {
          id: moving.id,
          expectVersion: this.latest(moving).version,
          newParentId: node.id,
        }),
      `已把「${moving.title}」移到「${node.title}」下面`,
      '移不了',
    );
    this.ui.treeSel.set(rootOf(this.data, node.id), moving.id);
  }

  /** `b`: mark the task that has to go first, then `b` on the one that waits for it (again = undo). */
  private markOrBlock(node: TaskNode): void {
    const ui = this.ui;
    const mark = ui.mark;
    if (mark?.kind !== 'dep') {
      ui.mark = { kind: 'dep', id: node.id };
      this.flash(`📌 「${node.title}」先做：选要等它的任务再按 b，esc 取消`);
      return;
    }
    if (mark.id === node.id) {
      ui.mark = null;
      this.flash('已取消标记');
      return;
    }
    const blocker = this.data.nodes.find((n) => n.id === mark.id);
    if (!blocker) {
      ui.mark = null;
      return;
    }
    const exists = this.data.deps.some(
      (x) => x.blockerId === blocker.id && x.blockedId === node.id,
    );
    const ids = { blockerId: blocker.id, blockedId: node.id };
    // Like M: a refused target keeps the mark, so another target can be tried (Mac mini 12/17).
    if (exists) {
      ui.mark = null;
      void this.act(
        () => this.deps.store.call('task.removeDep', ids),
        `已去掉：「${node.title}」不再等「${blocker.title}」`,
      );
      return;
    }
    this.deps.store.call('task.addDep', ids).then(
      () => {
        ui.mark = null;
        this.flash(`「${node.title}」现在等「${blocker.title}」做完`);
      },
      (e: unknown) => {
        this.flash(depRefusal(e), true);
      },
    );
  }

  /**
   * `K` (#109): have a reviewer check the split under the selected node, or under its parent when it
   * has no subtasks. Findings arrive as comments on the nodes; nothing in the tree changes.
   */
  private checkPlan(sel: TaskNode): void {
    const target =
      sel.childCount > 0 || sel.parentId === null
        ? sel
        : (this.data.nodes.find((n) => n.id === sel.parentId) ?? sel);
    this.deps.store.call('plan.check', { id: target.id }).then(
      () => {
        this.flash(`已请 reviewer 检查「${target.title}」的拆分，意见会挂到各节点上`);
      },
      (e: unknown) => {
        this.flash(planCheckRefusal(e), true);
      },
    );
  }

  /** `y` on a plan review: approve the draft tree as shown (CAS on the root's version). */
  private approvePlan(rootId: string | null): void {
    const root = rootId === null ? undefined : this.data.nodes.find((n) => n.id === rootId);
    if (!root) return;
    this.deps.store.call('plan.approve', { id: root.id, expectVersion: root.version }).then(
      () => {
        this.flash('已批准，开始按计划跑');
      },
      (e: unknown) => {
        this.flash(approveRefusal(e), true);
      },
    );
  }

  /**
   * `t`: check the node's work again (task.verify: verify commands, then a verifier against its
   * acceptance). The daemon closes the node's old verify_fail ask; a new result comes back as a
   * verdict on the node, and as a new ask if it fails again.
   */
  private verify(n: TaskNode): void {
    if (this.refuseDraft(n)) return;
    void this.act(
      () => this.deps.store.call('task.verify', { id: n.id }),
      `已开始重验「${n.title}」`,
    );
  }

  /**
   * Running, verifying or closing a draft would skip plan review: the daemon lets a run start on
   * one, so the TUI says no here. True when it refused.
   */
  private refuseDraft(n: TaskNode): boolean {
    if (n.phase !== 'draft') return false;
    this.flash('草稿还没批准，先按 y 批准', true);
    return true;
  }

  /** #108: keep the selected plan option; asks for the same key twice, like archiving. */
  private pickOption(sel: TaskNode): void {
    if (!sel.isOption) {
      this.flash('选中一个 🔀 方案再按 p', true);
      return;
    }
    if (this.planArmed !== `pick:${sel.id}`) {
      this.planArmed = `pick:${sel.id}`;
      this.flash(`再按一次 p，选「${sel.title}」（其他方案归档，^b h 里还能看）`);
      return;
    }
    this.planArmed = null;
    void this.act(
      () => this.deps.store.call('plan.pick', { id: sel.id, expectVersion: sel.version }),
      `已选「${sel.title}」，看一遍子任务再批准计划`,
    );
  }

  private planArmed: string | null = null;
  /** `d` armed on a node (`delete:<id>` or `archive:<id>`); the next key decides. */
  private removeArmed: string | null = null;
  /** Plan tab: root id armed by the first `y`. */
  private approveArmed: string | null = null;
  /** Tasks as this TUI last wrote them, until the tree it draws catches up (see latest()). */
  private readonly written = new Map<string, Task>();
  private edits: Promise<void> = Promise.resolve();

  private linksKey(k: Key, root: TaskNode | null): void {
    const links = this.links(root);
    if (k.name !== 'r') this.readyArmed = null;
    if (k.name === 'j' || k.name === 'down')
      this.ui.linkIdx = Math.min(links.length - 1, this.ui.linkIdx + 1);
    else if (k.name === 'k' || k.name === 'up') this.ui.linkIdx = Math.max(0, this.ui.linkIdx - 1);
    else if (k.name === 'p' || k.name === 'o' || k.name === 'enter') {
      const l = links[this.ui.linkIdx];
      if (l?.planRoot !== undefined) {
        openPlan(this.data, this.ui, l.planRoot);
        return;
      }
      if (k.name === 'p') return;
      if (l && this.openCodeLink(l)) return;
      if (l?.url) {
        this.deps.openUrl(l.url);
        this.flash(`已在浏览器打开 ${l.label}`);
      } else if (l) this.flash(l.label);
    } else if (k.name === 't') {
      const id = links[this.ui.linkIdx]?.verifyTaskId;
      const n = id === undefined ? undefined : this.data.nodes.find((x) => x.id === id);
      if (n) this.verify(n);
      else this.flash('t 重验：选一行 verdict');
    } else if (k.name === 'u' || k.name === 'f' || k.name === 'r') {
      const l = links[this.ui.linkIdx];
      if (l?.group !== 'PR' || !l.url || !root) return;
      this.prAction(k.name, l.url, l.label, root);
    }
  }

  /** The Links rows as drawn: the tree's links plus the selected node's files and verdict. */
  private links(root: TaskNode | null): Link[] {
    const d = this.data;
    return root ? linksOf(d, subtree(d, root.id), focusId(d, this.ui)) : [];
  }

  /**
   * 改动 rows: a file opens its patch in an overlay; an unmerged subtask is selected in the tree,
   * which makes the panel show that subtask's own files (§19.3: select a node ↔ filter the diff).
   */
  private openCodeLink(l: Link): boolean {
    if (l.child !== undefined) {
      const tree = currentTree(this.data, this.ui);
      if (tree) this.ui.treeSel.set(tree.rootId, l.child);
      this.ui.linkIdx = 0;
      this.flash(`已选中子任务：${l.label.replace(/^⏳ /, '')}`);
      return true;
    }
    if (l.file === undefined) return false;
    const { taskId, path } = l.file;
    void this.deps.store.patch(taskId, path).then(
      (p) => {
        this.output = {
          title: `diff ${path}${p.truncated ? ' · 太长，已截断' : ''}`,
          text: p.text,
          top: 0,
          diff: true,
        };
        this.render();
      },
      (e: unknown) => {
        this.flash(`看不了 diff：${e instanceof Error ? e.message : String(e)}`);
      },
    );
    return true;
  }

  /** The node the Links panel last showed, to reset its cursor when that changes. */
  private lastFocus: string | null = null;

  /** The `r` waiting for its second press, so one stray key can't mark a PR ready. */
  private readyArmed: string | null = null;

  /**
   * PR actions. `u` polls the PR's source here; `f` and `r` go to Captain with the task and the PR
   * (Q5, Luke 12/16): Captain picks the agent that owns the branch, and nothing merges from here.
   */
  private prAction(key: 'u' | 'f' | 'r', url: string, label: string, root: TaskNode): void {
    const store = this.deps.store;
    if (key === 'u') {
      void this.act(() => store.pollPr(url), `${label} 已刷新`);
      return;
    }
    const about = `[关于任务「${root.title}」(${root.id.slice(-8)})，PR ${url}]`;
    if (key === 'f') {
      const text = `${about} 请让负责这个 PR 的 agent 修好它：看失败的 CI 和 review 意见，修完推到同一个分支。不要合并。`;
      void this.act(() => store.call('captain.send', { text }), `已让 captain 安排修 ${label}`);
      return;
    }
    if (this.readyArmed !== url) {
      this.readyArmed = url;
      this.flash(`再按一次 r，把 ${label} 标成 ready for review`);
      return;
    }
    this.readyArmed = null;
    const text = `${about} 请把这个 PR 从 draft 标成 ready for review（gh pr ready）。只做这一步，不要合并。`;
    void this.act(
      () => store.call('captain.send', { text }),
      `已让 captain 把 ${label} 标成 ready`,
    );
  }

  /** The top-level task the screen is about: the task page's, or Home's selection. */
  private currentTop(): TaskNode | null {
    const d = this.data;
    const id = this.ui.screen.kind === 'task' ? this.ui.screen.rootId : homeRoot(d, this.ui)?.id;
    return d.nodes.find((n) => n.id === id) ?? null;
  }

  private archiveArmed: string | null = null;

  /** `^b B`: the same page in the browser version, through a one-time login link. */
  private async openInBrowser(): Promise<void> {
    try {
      const { url } = await this.deps.store.call('web.login', {});
      const ui = this.ui;
      // The fragment survives the login redirect, so the browser lands on this task.
      const hash = ui.screen.kind === 'task' ? `#/task/${ui.screen.rootId}` : '#/';
      this.deps.openUrl(`${url}${hash}`);
      this.flash('已在浏览器打开（登录链接 60 秒内有效）');
    } catch (e) {
      this.flash(e instanceof Error ? e.message : String(e), true);
    }
  }

  // --- archived tasks ----------------------------------------------------------------------------

  /** `^b h`: archived subtrees (task.tree hides them), newest first. */
  private async openArchived(keepIndex = 0): Promise<void> {
    const ui = this.ui;
    const view: Archived = { items: [], index: 0, armed: null, loading: true };
    ui.archived = view;
    this.schedule();
    try {
      const { nodes } = await this.deps.store.call('task.tree', {
        depth: 32,
        includeArchived: true,
      });
      const byId = new Map(nodes.map((n) => [n.id, n]));
      const archived = nodes.filter((n) => n.archivedAt !== null);
      // A root is archived while its parent is not (archiving takes the whole subtree).
      const roots = archived
        .filter((n) => n.parentId === null || byId.get(n.parentId)?.archivedAt === null)
        .sort((a, b) => (b.archivedAt ?? '').localeCompare(a.archivedAt ?? ''));
      const under = (rootId: string): TaskNode[] => {
        const out: TaskNode[] = [];
        const walk = (id: string): void => {
          for (const c of archived.filter((n) => n.parentId === id)) {
            out.push(c);
            walk(c.id);
          }
        };
        walk(rootId);
        return out;
      };
      // Closed (or reopened) while loading: leave the current one alone.
      if (ui.archived !== view) return;
      view.items = roots.map((root) => ({ root, nodes: [root, ...under(root.id)] }));
      view.index = Math.min(keepIndex, Math.max(0, roots.length - 1));
      view.loading = false;
    } catch (e) {
      if (ui.archived === view) ui.archived = null;
      this.flash(e instanceof Error ? e.message : String(e), true);
    }
    this.schedule();
  }

  private archivedKey(k: Key): void {
    const a = this.ui.archived;
    if (!a) return;
    const cur = a.items[a.index];
    if (k.name !== 'D') a.armed = null;
    switch (k.name) {
      case 'q':
      case 'escape':
        this.ui.archived = null;
        return;
      case 'j':
      case 'down':
        a.index = Math.min(a.items.length - 1, a.index + 1);
        return;
      case 'k':
      case 'up':
        a.index = Math.max(0, a.index - 1);
        return;
      case 'r':
        if (!cur) return;
        void this.act(async () => {
          await this.deps.store.call('task.unarchive', { id: cur.root.id });
          await this.openArchived(a.index);
        }, `已恢复「${cur.root.title}」`);
        return;
      case 'D': {
        if (!cur) return;
        const id = cur.root.id;
        if (a.armed?.id !== id) {
          // First press: a dry run says what would go; the second press deletes.
          void (async () => {
            try {
              const r = await this.deps.store.call('task.delete', { id }, { dryRun: true });
              a.armed = {
                id,
                summary: `${deleteSummary(r)}。再按一次 D 彻底删除，不能恢复`,
              };
            } catch (e) {
              this.flash(e instanceof Error ? e.message : String(e), true);
            }
            this.schedule();
          })();
          return;
        }
        a.armed = null;
        void this.act(async () => {
          await this.deps.store.call('task.delete', { id }, { confirmed: true });
          await this.openArchived(a.index);
        }, `已彻底删除「${cur.root.title}」`);
        return;
      }
    }
  }

  // --- mouse -------------------------------------------------------------------------------------

  private mouse(m: Mouse): void {
    const ui = this.ui;
    const hit = this.last ? hitAt(this.last.hits, m.x, m.y) : null;
    if (ui.menu) {
      if (m.kind !== 'down') return;
      const menu = ui.menu;
      ui.menu = null;
      if (hit?.kind === 'menu' && m.button === 'left') {
        const item = menu.items[hit.index];
        if (item) this.pickMenu(menu, item.action);
      }
      return;
    }
    if (this.output && m.kind === 'wheel') {
      this.output.top += m.button === 'up' ? -3 : 3;
      return;
    }
    if (ui.help || this.output) {
      if (m.kind === 'down') {
        ui.help = false;
        this.output = null;
      }
      return;
    }
    if (hit === null) return;
    if (m.kind === 'wheel') {
      this.wheel(hit, m.button === 'up' ? -1 : 1);
      return;
    }
    if (m.kind !== 'down') return;
    const key = JSON.stringify(hit);
    const now = Date.now();
    const double = this.lastClick?.key === key && now - this.lastClick.at < DOUBLE_CLICK_MS;
    this.lastClick = double ? null : { key, at: now };
    if (m.button === 'right') {
      if (hit.kind === 'node' || hit.kind === 'top') this.openMenu(hit.id, m.x, m.y);
      return;
    }
    if (m.button === 'left') this.click(hit, double);
  }

  private click(hit: HitTarget, double: boolean): void {
    const ui = this.ui;
    const d = this.data;
    ui.scrollMode = false;
    switch (hit.kind) {
      case 'home':
        ui.screen = { kind: 'home' };
        return;
      case 'home-focus':
        if (ui.screen.kind === 'home') ui.homeFocus = hit.focus;
        return;
      case 'task-focus':
        if (ui.screen.kind !== 'task') return;
        if (hit.focus === 'term') {
          if (this.pane) ui.taskFocus = 'term';
          else this.flash('这个节点没有活着的 run');
        } else ui.taskFocus = hit.focus;
        return;
      case 'top':
        ui.homeTask = hit.id;
        ui.homeFocus = 'tasks';
        if (double) openTask(d, ui, ui.treeSel.get(hit.id) ?? hit.id);
        return;
      case 'needs': {
        ui.needsIdx = hit.index;
        ui.homeFocus = 'needs';
        const a = d.asks[hit.index];
        if (double && a?.taskId) openTask(d, ui, a.taskId);
        return;
      }
      case 'node': {
        const root = rootOf(d, hit.id);
        ui.treeSel.set(root, hit.id);
        if (ui.screen.kind === 'home') {
          ui.homeFocus = 'tree';
          if (double) openTask(d, ui, hit.id);
        } else if (ui.taskTab === 'plan') ui.planFocus = 'tree';
        else {
          ui.taskFocus = 'tree';
          if (double) this.pendingTakeover = true;
        }
        return;
      }
      case 'link': {
        ui.linkIdx = hit.index;
        if (ui.screen.kind === 'home') ui.homeFocus = 'links';
        else ui.taskFocus = 'links';
        if (double) {
          const l = this.links(this.currentTop())[hit.index];
          if (l?.planRoot !== undefined) {
            openPlan(d, ui, l.planRoot);
            return;
          }
          if (l && this.openCodeLink(l)) return;
          if (l?.url) {
            this.deps.openUrl(l.url);
            this.flash(`已在浏览器打开 ${l.label}`);
          }
        }
        return;
      }
      case 'tab':
        if (ui.screen.kind === 'task') {
          if (hit.tab === 'plan') openPlan(d, ui, ui.screen.rootId);
          else ui.taskTab = 'task';
        }
        return;
      case 'plan-focus':
        ui.planFocus = hit.focus;
        return;
      case 'plan-row':
        ui.planFocus = 'md';
        ui.planCursor = hit.index;
        return;
      case 'menu':
        return;
    }
  }

  /** Double-click on a node on the task page: once its terminal is attached, take it over. */
  private pendingTakeover = false;

  private wheel(hit: HitTarget, dir: -1 | 1): void {
    const ui = this.ui;
    const step = (name: string): Key => ({ name, raw: '', ctrl: false, alt: false, shift: false });
    if (
      (hit.kind === 'task-focus' && hit.focus === 'term') ||
      (hit.kind === 'home-focus' && hit.focus === 'chat' && captainTerminal(this.data))
    ) {
      this.pane?.scroll(dir * 3);
      return;
    }
    if ((hit.kind === 'plan-focus' && hit.focus === 'md') || hit.kind === 'plan-row') {
      ui.planCursor = Math.max(0, ui.planCursor + dir * 3);
      return;
    }
    if (
      hit.kind === 'node' ||
      ((hit.kind === 'home-focus' || hit.kind === 'task-focus' || hit.kind === 'plan-focus') &&
        hit.focus === 'tree')
    ) {
      this.moveTree(step(dir < 0 ? 'k' : 'j'));
      return;
    }
    if (hit.kind === 'top' || (hit.kind === 'home-focus' && hit.focus === 'tasks')) {
      const prev = ui.homeFocus;
      ui.homeFocus = 'tasks';
      this.homeKey(step(dir < 0 ? 'k' : 'j'));
      ui.homeFocus = prev;
      return;
    }
    if (hit.kind === 'home-focus' && hit.focus === 'chat') {
      ui.chatBack = Math.max(0, ui.chatBack - dir * 3);
      return;
    }
    if (hit.kind === 'needs' || (hit.kind === 'home-focus' && hit.focus === 'needs')) {
      const n = this.data.asks.length;
      ui.needsIdx = Math.max(0, Math.min(n - 1, ui.needsIdx + dir));
    }
  }

  private openMenu(nodeId: string, x: number, y: number): void {
    const d = this.data;
    const items = this.menuItems(nodeId);
    if (!items) return;
    this.ui.treeSel.set(rootOf(d, nodeId), nodeId);
    this.ui.menu = { x, y, nodeId, items, index: 0 };
  }

  /**
   * A menu stays open while the tree changes under it: its items follow the node's state, so a
   * menu opened a moment before the TUI heard of a change (done → reopened) does not offer the
   * old state's actions (CI flake, #179). The cursor stays on the same action; an armed confirm
   * is left as it is.
   */
  private refreshMenu(): void {
    const menu = this.ui.menu;
    if (!menu || menu.armed !== undefined) return;
    const items = this.menuItems(menu.nodeId);
    if (!items) {
      this.ui.menu = null;
      return;
    }
    const same =
      items.length === menu.items.length &&
      items.every((it, i) => {
        const was = menu.items[i];
        if (was === undefined) return false;
        return it.action === was.action && it.label === was.label;
      });
    if (same) return;
    const was = menu.items[menu.index]?.action;
    const index = Math.max(
      0,
      items.findIndex((it) => it.action === was),
    );
    this.ui.menu = { ...menu, items, index };
  }

  private menuItems(nodeId: string): { label: string; action: MenuAction }[] | null {
    const d = this.data;
    const node = d.nodes.find((n) => n.id === nodeId);
    if (!node) return null;
    const run = runOf(d, node);
    const ask = asksFor(d, nodeId)[0];
    const items: { label: string; action: MenuAction }[] = [];
    if (this.ui.screen.kind === 'home') items.push({ label: '打开任务页', action: 'open' });
    items.push({
      label: run?.endedAt === null ? '发消息（直接给 agent）' : '发消息（经 captain）',
      action: 'message',
    });
    if (run?.endedAt === null) items.push({ label: '接管终端', action: 'takeover' });
    if (ask?.kind === 'permission' && decidableInCaptain(ask)) {
      items.push({ label: '允许', action: 'allow' });
      items.push({ label: '拒绝', action: 'deny' });
    }
    items.push(...taskActions(node, run));
    items.push({ label: '在浏览器打开', action: 'browser' });
    return items;
  }

  /** `m`: the menu for the selected node, drawn at its box (or row) like a right-click there. */
  private menuForSelection(): void {
    const d = this.data;
    const ui = this.ui;
    const node =
      ui.screen.kind === 'home' && ui.homeFocus === 'tasks'
        ? homeRoot(d, ui)
        : (currentTree(d, ui)?.sel ?? null);
    if (!node) {
      this.flash('先选一个任务', true);
      return;
    }
    const at = this.last?.hits.find(
      (h) => (h.target.kind === 'node' || h.target.kind === 'top') && h.target.id === node.id,
    );
    this.openMenu(node.id, at ? at.x + 2 : 4, at ? at.y + 1 : 2);
  }

  private menuKey(k: Key): void {
    const menu = this.ui.menu;
    if (!menu) return;
    if (k.name === 'escape' || k.name === 'q') this.ui.menu = null;
    else if (k.name === 'j' || k.name === 'down')
      menu.index = Math.min(menu.items.length - 1, menu.index + 1);
    else if (k.name === 'k' || k.name === 'up') menu.index = Math.max(0, menu.index - 1);
    else if (k.name === 'enter') {
      this.ui.menu = null;
      const item = menu.items[menu.index];
      if (item) this.pickMenu(menu, item.action);
    }
  }

  /** Archive and delete ask twice: the first pick re-opens the menu with the item armed. */
  private pickMenu(menu: Menu, action: MenuAction): void {
    if ((action === 'archive' || action === 'delete') && menu.armed !== action) {
      void this.armMenu(menu, action);
      return;
    }
    this.runMenu(action, menu.nodeId);
  }

  private async armMenu(menu: Menu, action: 'archive' | 'delete'): Promise<void> {
    const d = this.data;
    const ids = new Set(subtree(d, menu.nodeId).map((n) => n.id));
    const live = [...d.runs.values()].filter(
      (r) => r.endedAt === null && r.taskId !== null && ids.has(r.taskId),
    );
    const stops = live.length > 0 ? `，先停掉 ${String(live.length)} 个 run` : '';
    let summary =
      action === 'archive'
        ? `归档 ${String(ids.size)} 个任务${stops}（^b h 里能恢复）`
        : `彻底删除 ${String(ids.size)} 个任务${stops}，不能恢复`;
    if (action === 'delete' && live.length === 0) {
      try {
        const r = await this.deps.store.call('task.delete', { id: menu.nodeId }, { dryRun: true });
        summary = `${deleteSummary(r)}，不能恢复`;
      } catch (e) {
        this.flash(e instanceof Error ? e.message : String(e), true);
        return;
      }
    }
    const items = menu.items.map((it) =>
      it.action === action
        ? {
            ...it,
            label: action === 'archive' ? '⚠ 再按 enter 确认归档' : '⚠ 再按 enter 确认彻底删除',
          }
        : it,
    );
    // Enter confirms: the armed item is selected even when the first pick was a click.
    const index = Math.max(
      0,
      items.findIndex((it) => it.action === action),
    );
    this.ui.menu = { ...menu, items, index, armed: action };
    this.flash(summary, action === 'delete');
  }

  private runMenu(action: MenuAction, nodeId: string): void {
    const ui = this.ui;
    const d = this.data;
    const ask = asksFor(d, nodeId)[0];
    switch (action) {
      case 'open':
        openTask(d, ui, nodeId);
        return;
      case 'message':
        if (ui.screen.kind === 'home') ui.homeFocus = 'tree';
        else ui.taskFocus = 'tree';
        ui.inline = { nodeId, text: '' };
        return;
      case 'takeover':
        if (ui.screen.kind === 'home') openTask(d, ui, nodeId);
        this.pendingTakeover = true;
        return;
      case 'allow':
        if (ask)
          void this.act(
            () => this.deps.store.call('ask.decide', { id: ask.id, decision: 'allow' }),
            '已允许',
          );
        return;
      case 'deny':
        if (ask) {
          if (ui.screen.kind === 'home') openTask(d, ui, nodeId);
          ui.reply = { askId: ask.id, kind: 'deny', text: '' };
        }
        return;
      case 'browser':
        void this.openInBrowser();
        return;
      case 'start':
      case 'rerun':
      case 'stop':
      case 'done':
      case 'cancel':
      case 'blocked':
      case 'reopen':
      case 'verify':
      case 'child':
      case 'rename':
      case 'brief':
      case 'acceptance':
      case 'model':
      case 'archive':
      case 'delete':
        this.taskAction(action, nodeId);
        return;
      case 'move':
      case 'dep': {
        const node = d.nodes.find((n) => n.id === nodeId);
        if (node) {
          if (action === 'move') this.markOrMove(node);
          else this.markOrBlock(node);
        }
        return;
      }
    }
  }

  private taskAction(action: MenuAction, nodeId: string): void {
    const d = this.data;
    const ui = this.ui;
    const store = this.deps.store;
    const node = d.nodes.find((n) => n.id === nodeId);
    if (!node) return;
    const run = runOf(d, node);
    const live = run?.endedAt === null ? run : null;
    if (DRAFT_HIDDEN.has(action) && this.refuseDraft(node)) return;
    const intent = (to: 'done' | 'cancelled' | 'blocked' | 'todo', ok: string) =>
      void this.act(
        () =>
          store.call('task.update', {
            id: node.id,
            expectVersion: node.version,
            patch: { intent: to },
          }),
        ok,
      );
    const edit = (field: 'title' | 'brief' | 'acceptance' | 'model', label: string) => {
      const value = field === 'model' ? (node.model ?? '') : node[field];
      ui.prompt = {
        kind: 'edit',
        field,
        label,
        text: field === 'brief' || field === 'acceptance' ? toLine(value) : value,
        taskId: node.id,
        version: node.version,
      };
    };
    switch (action) {
      case 'start':
        void this.act(
          () => store.call('run.start', { taskId: node.id }),
          `已启动「${node.title}」`,
        );
        return;
      case 'rerun':
        ui.prompt = {
          kind: 'rerun',
          label: live ? '停掉现在的 run，用这个模型重跑' : '用这个模型重跑',
          text: run?.model ?? node.model ?? '',
          taskId: node.id,
        };
        return;
      case 'stop':
        if (live)
          void this.act(
            () => store.call('run.stop', { id: live.id }, { confirmed: true }),
            `已停止「${node.title}」的 run`,
          );
        return;
      case 'done':
        // The daemon stops a done task's runs; say so, it was a surprise on the Mac mini.
        intent('done', `「${node.title}」标为完成${live ? '，正在跑的 run 会被停掉' : ''}`);
        return;
      case 'cancel':
        intent('cancelled', `「${node.title}」已取消${live ? '，正在跑的 run 会被停掉' : ''}`);
        return;
      case 'blocked':
        intent('blocked', `「${node.title}」标为卡住`);
        return;
      case 'reopen':
        intent('todo', `「${node.title}」重新打开`);
        return;
      case 'verify':
        void this.act(
          () => store.call('task.verify', { id: node.id }),
          `已开始验收「${node.title}」（verifier 跑完结果进树和等你）`,
        );
        return;
      case 'child':
        ui.prompt = {
          kind: 'child',
          label: `「${node.title}」下加子任务`,
          text: '',
          taskId: node.id,
        };
        return;
      case 'rename':
        edit('title', '改名');
        return;
      case 'brief':
        edit('brief', '改 brief（⏎ 是换行，⌥enter 加一个）');
        return;
      case 'acceptance':
        edit('acceptance', '改验收标准（⏎ 是换行，⌥enter 加一个）');
        return;
      case 'model':
        edit('model', '改模型（haiku / sonnet / opus，空 = 默认）');
        return;
      case 'archive':
        void this.act(async () => {
          await store.call('task.archive', { id: node.id, stopRuns: true });
          if (node.parentId === null) ui.screen = { kind: 'home' };
        }, `已归档「${node.title}」（^b h 能恢复）`);
        return;
      case 'delete':
        void this.act(async () => {
          // The daemon refuses to delete a subtree with live runs; the person already confirmed.
          const ids = new Set(subtree(d, node.id).map((n) => n.id));
          for (const r of d.runs.values())
            if (r.endedAt === null && r.taskId !== null && ids.has(r.taskId))
              await store.call('run.stop', { id: r.id, force: true }, { confirmed: true });
          await store.call('task.delete', { id: node.id }, { confirmed: true });
          if (node.parentId === null) ui.screen = { kind: 'home' };
        }, `已彻底删除「${node.title}」`);
        return;
      case 'open':
      case 'message':
      case 'takeover':
      case 'allow':
      case 'deny':
      case 'browser':
      case 'move':
      case 'dep':
        return;
    }
  }

  // --- scroll mode and prompts -------------------------------------------------------------------

  private scrollKey(k: Key): void {
    const pane = this.pane;
    const half = Math.max(1, Math.floor(this.deps.screen.rows() / 2));
    if (!pane || k.name === 'q' || k.name === 'escape') {
      this.ui.scrollMode = false;
      pane?.toBottom();
      return;
    }
    const by: Record<string, number> = {
      k: -1,
      up: -1,
      j: 1,
      down: 1,
      u: -half,
      pageup: -half,
      d: half,
      pagedown: half,
      g: -1_000_000,
      G: 1_000_000,
    };
    const n = by[k.name];
    if (n !== undefined) pane.scroll(n);
  }

  private promptKey(k: Key): void {
    const p = this.ui.prompt;
    if (!p) return;
    switch (k.name) {
      case 'escape':
        this.ui.prompt = null;
        return;
      case 'backspace':
        p.text = Array.from(p.text).slice(0, -1).join('');
        return;
      case 'enter':
        if (k.alt && p.kind === 'edit') {
          p.text += ' ⏎ ';
          return;
        }
        this.ui.prompt = null;
        this.submitPrompt(p, p.text.trim());
        return;
      default:
        if (k.ctrl && k.name === 'u') p.text = '';
        else if (!k.ctrl && !k.alt && k.raw.length > 0 && !k.raw.startsWith('\x1b'))
          p.text += k.raw;
    }
  }

  private submitPrompt(p: Prompt, text: string): void {
    const { kind, taskId, version, title } = p;
    const store = this.deps.store;
    const created = (task: { id: string }) => {
      this.ui.homeTask = task.id;
      this.ui.screen = { kind: 'home' };
      this.ui.homeFocus = 'tasks';
    };
    if (kind === 'edit' && taskId !== undefined && version !== undefined && p.field) {
      const field = p.field;
      // Clearing the model means "use the default"; an empty title is not allowed.
      if (text === '' && field !== 'model') return;
      const value = field === 'brief' || field === 'acceptance' ? fromLine(text) : text;
      void this.act(
        () =>
          store.call('task.update', {
            id: taskId,
            expectVersion: version,
            patch: field === 'model' ? { model: value === '' ? null : value } : { [field]: value },
          }),
        '已保存',
      );
      return;
    }
    if (text === '') return;
    if (kind === 'comment' && p.comment) {
      const c = p.comment;
      void this.act(
        () => store.call('comment.add', { ...c, body: text }),
        c.field === 'node' ? '已评论这个节点' : '已评论',
      );
      return;
    }
    if (kind === 'reply' && p.threadId !== undefined) {
      const threadId = p.threadId;
      void this.act(() => store.call('comment.reply', { threadId, body: text }), '已回复');
      return;
    }
    if (kind === 'child' && taskId !== undefined) {
      void this.act(async () => {
        const { task } = await store.call('task.create', { title: text, parentId: taskId });
        this.ui.treeSel.set(rootOf(this.data, taskId), task.id);
      }, `已加子任务「${text}」`);
      return;
    }
    if (kind === 'rerun' && taskId !== undefined) {
      void this.act(async () => {
        const node = this.data.nodes.find((n) => n.id === taskId);
        const run = node ? runOf(this.data, node) : null;
        if (run?.endedAt === null)
          await store.call('run.stop', { id: run.id }, { confirmed: true });
        await store.call('run.start', { taskId, model: text });
      }, `已用 ${text} 重跑`);
      return;
    }
    if (kind === 'new') {
      void this.act(async () => {
        // A workspace of repositories (§15.1) leaves the choice to the person, made here and not
        // when the first agent fails to start (§15.2).
        const ws = await store.call('system.repos', {});
        if (!ws.workspaceIsRepo) {
          const names = ws.repos.length > 0 ? ws.repos.join(' / ') : '工作区下没有仓库';
          this.ui.prompt = {
            kind: 'repo',
            label: `「${text}」在哪个仓库（${names}；- = 不用仓库）`,
            text: '',
            title: text,
          };
          // Set after an await: nothing else redraws, and keys typed meanwhile went to a prompt
          // nobody could see (Mac mini 12/17).
          this.schedule();
          return;
        }
        created((await store.call('task.create', { title: text, phase: 'draft' })).task);
        this.flash(`已建草稿「${text}」${DRAFT_NEXT}`);
      }, '');
      return;
    }
    if (kind === 'repo') {
      if (title === undefined) return;
      const where = text === '-' ? { noRepo: true } : { repo: text };
      void this.act(
        async () => {
          created((await store.call('task.create', { title, ...where, phase: 'draft' })).task);
        },
        `${text === '-' ? `已建草稿「${title}」（无仓库）` : `已建草稿「${title}」（仓库 ${text}）`}${DRAFT_NEXT}`,
      );
      return;
    }
    if (kind === 'rename') {
      if (taskId === undefined || version === undefined) return;
      void this.act(
        () =>
          store.call('task.update', {
            id: taskId,
            expectVersion: version,
            patch: { title: text },
          }),
        '已改名',
      );
      return;
    }
    void this.command(text);
  }

  /** Long output scrolls; a short one (nothing to scroll) closes on any key, as before. */
  private outputKey(k: Key): void {
    const out = this.output;
    if (!out) return;
    const page = Math.max(1, this.deps.screen.rows() - 4);
    const by: Record<string, number> = {
      k: -1,
      up: -1,
      j: 1,
      down: 1,
      u: -Math.floor(page / 2),
      d: Math.floor(page / 2),
      pageup: -page,
      pagedown: page,
      space: page,
      g: -1_000_000,
      G: 1_000_000,
    };
    const n = by[k.name];
    if (n !== undefined && out.long === true) out.top = Math.max(0, out.top + n);
    else this.output = null;
  }

  /** `^b :` — a capi command, in-process; its output in an overlay. */
  private async command(line: string): Promise<void> {
    const run = this.deps.runCli;
    if (!run) {
      this.flash('这个版本不能在这里跑命令', true);
      return;
    }
    const argv = splitArgs(line.replace(/^capi\s+/, ''));
    // These take over the terminal themselves; inside the TUI they would fight it.
    if (argv[0] === 'tui' || (argv[0] === 'run' && argv[1] === 'attach') || argv[0] === 'open') {
      this.flash(`capi ${argv.slice(0, 2).join(' ')} 要在 TUI 外面跑`, true);
      return;
    }
    const r = await run(argv);
    this.output = { title: `capi ${line} · exit ${String(r.code)}`, text: r.out, top: 0 };
    this.schedule();
  }

  private typeText(text: string): void {
    const ui = this.ui;
    if (ui.inline) ui.inline.text += text;
    else if (ui.reply) ui.reply.text += text;
    else if (ui.screen.kind === 'home' && ui.homeFocus === 'chat') ui.chatInput += text;
  }

  private editKey(k: Key): void {
    const ui = this.ui;
    const get = (): string => ui.inline?.text ?? ui.reply?.text ?? ui.chatInput;
    const put = (s: string): void => {
      if (ui.inline) ui.inline.text = s;
      else if (ui.reply) ui.reply.text = s;
      else ui.chatInput = s;
    };
    switch (k.name) {
      case 'escape':
        if (ui.inline) ui.inline = null;
        else if (ui.reply) ui.reply = null;
        else ui.homeFocus = 'tasks';
        return;
      case 'backspace': {
        const chars = Array.from(get());
        chars.pop();
        put(chars.join(''));
        return;
      }
      case 'tab':
        if (!ui.inline && !ui.reply) ui.homeFocus = 'needs';
        return;
      case 'up':
      case 'down':
      case 'pageup':
      case 'pagedown': {
        // In the chat box the arrows scroll the conversation (the input is one line).
        if (ui.inline || ui.reply) return;
        const page = Math.max(1, this.deps.screen.rows() - 10);
        const by = { up: 1, down: -1, pageup: page, pagedown: -page }[k.name];
        ui.chatBack = Math.max(0, ui.chatBack + by);
        return;
      }
      case 'enter':
        // Enter sends; Alt+Enter, Shift+Enter (where the terminal reports it) and Ctrl+J add a line.
        if (k.alt || k.shift) put(`${get()}\n`);
        else this.submit();
        return;
      default:
        if (k.ctrl && k.name === 'j') put(`${get()}\n`);
        else if (k.ctrl && k.name === 'u') put('');
        else if (!k.ctrl && !k.alt && k.raw.length > 0 && !k.raw.startsWith('\x1b'))
          put(get() + k.raw);
    }
  }

  private submit(): void {
    const ui = this.ui;
    const d = this.data;
    if (ui.inline) {
      const text = ui.inline.text.trim();
      const node = d.nodes.find((n) => n.id === ui.inline?.nodeId);
      ui.inline = null;
      if (text === '' || !node) return;
      // A node with a live agent gets the message straight from you, so the agent reads it as your
      // own words (#132): relayed by Captain it reads as another Claude session's, and the agent
      // rightly refuses what only you can allow.
      const run = runOf(d, node);
      if (run?.endedAt === null) {
        void this.act(
          () => this.deps.store.call('run.send', { id: run.id, text }),
          '已直接发给 agent（以你的身份），回复在它的终端里',
        );
        return;
      }
      // No agent yet: Captain routes it (canvas decision), with the task's id to find the work; the
      // person never sees ids.
      const msg = `[关于任务「${node.title}」(${node.id.slice(-8)})] ${text}`;
      void this.act(
        () => this.deps.store.call('captain.send', { text: msg }),
        '已发给 captain，回复在 Home 的聊天里',
      );
      return;
    }
    if (ui.reply) {
      const r = ui.reply;
      ui.reply = null;
      if (r.kind === 'deny')
        void this.act(
          () =>
            this.deps.store.call('ask.decide', {
              id: r.askId,
              decision: 'deny',
              ...(r.text.trim() === '' ? {} : { message: r.text.trim() }),
            }),
          '已拒绝',
        );
      else if (r.text.trim() !== '')
        void this.act(
          () => this.deps.store.call('ask.answer', { id: r.askId, text: r.text.trim() }),
          r.kind === 'sendback' ? '已打回，备注发给了 captain' : '已回答',
        );
      else if (r.kind === 'sendback') this.flash('打回要写一句为什么', true);
      return;
    }
    const text = ui.chatInput.trim();
    if (text === '') return;
    ui.chatInput = '';
    ui.chatBack = 0;
    void this.act(() => this.deps.store.call('captain.send', { text }), '');
  }

  private async act(fn: () => Promise<unknown>, ok: string): Promise<void> {
    try {
      await fn();
      if (ok !== '') this.flash(ok);
    } catch (e) {
      this.flash(e instanceof Error ? e.message : String(e), true);
    }
  }
}

const TASK_RESULT = z.object({ task: TaskSchema });

/** task.addDep's refusals (cycle, deadlock with the tree) in the TUI's words. */
export function depRefusal(e: unknown, verb = '加不了'): string {
  const msg = e instanceof Error ? e.message : String(e);
  if (msg.includes('deadlock'))
    return `${verb}：会卡死，上级要等子任务都做完，子任务就不能再等上级`;
  if (msg.includes('cycle')) return `${verb}：依赖会绕成一圈，谁都开始不了`;
  if (msg.includes('under itself')) return `${verb}：不能移到它自己或它的子任务下面`;
  return msg;
}

// Loose on purpose: a newer daemon may add problem kinds; those show by name.
const REFUSAL = z.object({
  data: z.object({ problems: z.array(z.object({ problem: z.string(), message: z.string() })) }),
});
const PROBLEM_TEXT = {
  no_brief: '缺 brief',
  no_acceptance: '缺完成条件',
  deadlock: '依赖成环，永远开始不了',
  parent_is_draft: '上级计划还是草稿',
  unpicked_options: '还有没选的拆分方案',
} as const;

const CODED = z.object({ code: z.string() });

/** `K` refused: the daemon's English message, said the way the rest of the TUI speaks. */
export function planCheckRefusal(e: unknown): string {
  const code = CODED.safeParse(e).data?.code;
  if (code === 'conflict') return '这棵树已经在检查了，等它的意见出来再按 K';
  if (code === 'validation') return '这里没有可检查的拆分：先加子任务';
  return `检查没开始：${e instanceof Error ? e.message : String(e)}`;
}

/** plan.approve's refusal in the TUI's language: each leaf and what it lacks. */
export function approveRefusal(e: unknown): string {
  const r = REFUSAL.safeParse(e);
  if (!r.success) return `批准失败：${e instanceof Error ? e.message : String(e)}`;
  const parts = r.data.data.problems.map((p) => {
    const title = /^"(.+?)"/.exec(p.message)?.[1];
    const what = (PROBLEM_TEXT as Record<string, string | undefined>)[p.problem] ?? p.problem;
    return title === undefined ? what : `「${title}」${what}`;
  });
  return `批准被拒：${parts.join('；')}`;
}

/** For callers that know a node id and want the page it lives on. */
export function rootFor(d: Data, id: string): string {
  return rootOf(d, id);
}

/** Shell-like split: spaces separate, quotes group, no expansion (nothing runs a shell). */
export function splitArgs(line: string): string[] {
  const out: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  let any = false;
  for (const ch of line) {
    if (quote) {
      if (ch === quote) quote = null;
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      any = true;
    } else if (ch === ' ' || ch === '\t') {
      if (any || cur !== '') out.push(cur);
      cur = '';
      any = false;
    } else cur += ch;
  }
  if (any || cur !== '') out.push(cur);
  return out;
}

/**
 * ^b c makes a draft (it goes through plan review like Captain's). Where to go from there, said
 * once when it is made.
 */
const DRAFT_NEXT = '：+ 加子任务或 ^b C 让 captain 拆，好了按 y 批准';

/** What a draft cannot do before its plan is approved: hidden from its menu, refused by key. */
const DRAFT_HIDDEN: ReadonlySet<MenuAction> = new Set([
  'start',
  'rerun',
  'done',
  'verify',
  // A draft is deleted (d d), not cancelled; blocked is a state of work that has started.
  'cancel',
  'blocked',
]);

/** The task part of a node's menu, by what makes sense in its state. */
function taskActions(
  node: TaskNode,
  run: ReturnType<typeof runOf>,
): { label: string; action: MenuAction }[] {
  const live = run?.endedAt === null;
  const closed = node.intent === 'done' || node.intent === 'cancelled';
  const out: { label: string; action: MenuAction }[] = [];
  if (live) out.push({ label: '停止 run', action: 'stop' });
  else if (!closed) out.push({ label: '启动 run', action: 'start' });
  out.push({ label: '换模型重跑…', action: 'rerun' });
  if (closed) out.push({ label: '重新打开', action: 'reopen' });
  else {
    out.push({ label: '标为完成', action: 'done' });
    out.push({ label: '取消任务', action: 'cancel' });
    if (node.intent !== 'blocked') out.push({ label: '标为卡住', action: 'blocked' });
  }
  out.push({ label: '验收（跑 verifier）', action: 'verify' });
  out.push({ label: '加子任务…', action: 'child' });
  out.push({ label: '改名…', action: 'rename' });
  out.push({ label: '改 brief…', action: 'brief' });
  out.push({ label: '改验收标准…', action: 'acceptance' });
  out.push({ label: '改模型…', action: 'model' });
  out.push({ label: '移到别的任务下（M）', action: 'move' });
  out.push({ label: '设依赖：它先做（b）', action: 'dep' });
  out.push({ label: '归档…', action: 'archive' });
  out.push({ label: '删除…', action: 'delete' });
  return node.phase === 'draft' ? out.filter((it) => !DRAFT_HIDDEN.has(it.action)) : out;
}

/** Multi-line text in the one-line prompt: line breaks show as ⏎ and come back on save. */
function toLine(text: string): string {
  return text.replace(/\r?\n/g, ' ⏎ ');
}

function fromLine(text: string): string {
  return text
    .split(/ ?⏎ ?/)
    .map((l) => l.trimEnd())
    .join('\n');
}

function firstWords(s: string): string {
  const l = s.split('\n')[0] ?? '';
  return l.length > 20 ? `${l.slice(0, 20)}…` : l;
}

function deleteSummary(r: {
  tasks: number;
  runs: number;
  dirtyWorktrees: string[];
  unmergedBranches: string[];
  openPrs: string[];
  repo?: string | null | undefined;
  dir?: string | null | undefined;
}): string {
  const warn = [
    r.dirtyWorktrees.length > 0 ? `${String(r.dirtyWorktrees.length)} 个工作区有未提交改动` : '',
    r.unmergedBranches.length > 0 ? `${String(r.unmergedBranches.length)} 个分支未合并` : '',
    r.openPrs.length > 0 ? `${String(r.openPrs.length)} 个 PR 还开着` : '',
  ].filter((x) => x !== '');
  const where =
    typeof r.repo === 'string'
      ? `（仓库 ${r.repo}）`
      : typeof r.dir === 'string'
        ? `（无仓库，目录 ${r.dir}）`
        : '';
  return `会删掉 ${String(r.tasks)} 个任务${where}、${String(r.runs)} 个 run 和它们的日志${warn.length > 0 ? `；注意：${warn.join('，')}` : ''}`;
}
