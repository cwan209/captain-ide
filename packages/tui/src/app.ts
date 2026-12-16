import type { Credential, TaskNode } from '@captain/protocol';
import { type InputEvent, type Key, KeyParser } from './keys.ts';
import { type Data, linksOf, rootOf, runOf, subtree, topLevel, treeItems } from './model.ts';
import { diff, Grid } from './screen.ts';
import type { Store } from './store.ts';
import { type OpenTerminal, TermPane } from './termpane.ts';
import { layoutBoxes, listOrder } from './tree.ts';
import {
  asksFor,
  currentTree,
  homeRoot,
  initialUi,
  nextNeedsYou,
  openTask,
  type Ui,
} from './ui.ts';
import { drawHelp, drawHome, drawTask } from './views.ts';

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
}

const ENTER = '\x1b[?1049h\x1b[?2004h\x1b[?25l\x1b[H\x1b[2J';
const LEAVE = '\x1b[?2004l\x1b[?25h\x1b[0m\x1b[?1049l';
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
  /** After ^b d nothing may draw again: a late event would re-attach a terminal and keep us alive. */
  private stopped = false;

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
    const tree = currentTree(d, this.ui);
    if (tree) {
      for (const n of tree.nodes) this.deps.store.watchLinks(n.id);
      for (const l of linksOf(d, tree.nodes))
        if (l.group === 'PR' && l.url) this.deps.store.watchPr(l.url);
    }
    if (this.ui.screen.kind === 'home') {
      drawHome(g, d, this.ui);
      this.setPane(null, null);
    } else {
      const sel = tree?.sel ?? null;
      const run = sel ? runOf(d, sel) : null;
      // Draw once to learn where the terminal goes, attach or resize, then draw with its screen.
      const frame = drawTask(g, d, this.ui, this.pane);
      this.setPane(run?.endedAt === null ? run.id : null, frame.termArea);
      if (this.pane && frame.termArea) {
        const again = new Grid(g.cols, g.rows);
        drawTask(again, d, this.ui, this.pane);
        if (this.ui.help) drawHelp(again);
        this.flush(again);
        return;
      }
    }
    if (this.ui.help) drawHelp(g);
    this.flush(g);
  }

  /** Take over the focused terminal's run, and hand back the one we held before, if any. */
  private syncTakeover(want: string | null): void {
    if (want === this.takenOver) return;
    const prev = this.takenOver;
    this.takenOver = want;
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

  flash(text: string, error = false): void {
    this.ui.flash = { text, error };
    if (this.flashTimer) clearTimeout(this.flashTimer);
    this.flashTimer = setTimeout(() => {
      this.ui.flash = null;
      this.schedule();
    }, FLASH_MS);
    this.schedule();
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
    if (ui.help) {
      ui.help = false;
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
      this.typeText(ev.text.replace(/\r?\n/g, ' '));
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
    return this.ui.screen.kind === 'task' && this.ui.taskFocus === 'term' && this.pane !== null;
  }

  private editing(): boolean {
    const ui = this.ui;
    return (
      ui.inline !== null ||
      ui.reply !== null ||
      (ui.screen.kind === 'home' && ui.homeFocus === 'chat')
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
        if (ui.screen.kind === 'task') {
          ui.taskFocus = ui.taskFocus === 'term' ? 'tree' : this.pane ? 'term' : 'tree';
          if (ui.taskFocus === 'tree') ui.zoom = false;
        }
        return;
      case '?':
        ui.help = true;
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
    const order = ['needs', 'tasks', 'tree', 'links', 'chat'] as const;
    if (k.name === 'tab') {
      const i = order.indexOf(ui.homeFocus);
      ui.homeFocus = order[(i + (k.shift ? order.length - 1 : 1)) % order.length] ?? 'tasks';
      return;
    }
    if (k.name === ']') {
      nextNeedsYou(d, ui);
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
    if (k.name === 'tab') {
      ui.taskFocus = ui.taskFocus === 'links' ? 'tree' : 'links';
      return;
    }
    if (k.name === ']') {
      nextNeedsYou(d, ui);
      return;
    }
    if (k.name === 'v') {
      ui.treeMode = ui.treeMode === 'boxes' ? 'list' : 'boxes';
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
    if (this.moveTree(k)) return;
    const sel = tree?.sel;
    if (!sel) return;
    const ask = asksFor(d, sel.id)[0];
    switch (k.name) {
      case 'enter':
        if (this.pane) ui.taskFocus = 'term';
        else this.flash('这个节点还没有 run');
        return;
      case 'i':
        ui.inline = { nodeId: sel.id, text: '' };
        return;
      case 'y':
        if (ask?.kind === 'permission')
          void this.act(
            () => this.deps.store.call('ask.decide', { id: ask.id, decision: 'allow' }),
            '已允许',
          );
        return;
      case 'n':
        if (ask?.kind === 'permission') ui.reply = { askId: ask.id, kind: 'deny', text: '' };
        return;
      case 'r':
        if (ask) {
          const leader = this.leaderFor(sel);
          if (leader === null) this.flash('上面没有 leader 可以转', true);
          else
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
        if (ask && ask.kind !== 'permission')
          ui.reply = { askId: ask.id, kind: 'answer', text: '' };
        return;
      case 'x':
        if (ask && ask.kind !== 'permission')
          void this.act(() => this.deps.store.call('ask.dismiss', { id: ask.id }), '已不处理');
        return;
    }
  }

  /** The nearest live leader above (or on) a node: where `r` sends a permission ask. */
  private leaderFor(n: TaskNode): string | null {
    const d = this.data;
    const byId = new Map<string, TaskNode>(d.nodes.map((x) => [x.id, x]));
    let cur: TaskNode | undefined = n;
    while (cur) {
      const id = cur.leaderRunId;
      const run = id === null ? undefined : d.runs.get(id);
      if (run?.endedAt === null) return run.id;
      cur = cur.parentId === null ? undefined : byId.get(cur.parentId);
    }
    return null;
  }

  private linksKey(k: Key, root: TaskNode | null): void {
    const d = this.data;
    const links = root ? linksOf(d, subtree(d, root.id)) : [];
    if (k.name !== 'r') this.readyArmed = null;
    if (k.name === 'j' || k.name === 'down')
      this.ui.linkIdx = Math.min(links.length - 1, this.ui.linkIdx + 1);
    else if (k.name === 'k' || k.name === 'up') this.ui.linkIdx = Math.max(0, this.ui.linkIdx - 1);
    else if (k.name === 'o' || k.name === 'enter') {
      const l = links[this.ui.linkIdx];
      if (l?.url) {
        this.deps.openUrl(l.url);
        this.flash(`已在浏览器打开 ${l.label}`);
      } else if (l) this.flash(l.label);
    } else if (k.name === 'u' || k.name === 'f' || k.name === 'r') {
      const l = links[this.ui.linkIdx];
      if (l?.group !== 'PR' || !l.url || !root) return;
      this.prAction(k.name, l.url, l.label, root);
    }
  }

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
      case 'enter':
        this.submit();
        return;
      default:
        if (k.ctrl && k.name === 'u') put('');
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
      // Captain routes it (canvas decision): it gets the task's id to find the agent, the person
      // never sees ids.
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
          '已回答',
        );
      return;
    }
    const text = ui.chatInput.trim();
    if (text === '') return;
    ui.chatInput = '';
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

/** For callers that know a node id and want the page it lives on. */
export function rootFor(d: Data, id: string): string {
  return rootOf(d, id);
}
