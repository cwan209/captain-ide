# Captain 技术方案（v0.1 草稿）

> 状态：草稿，待 Luke review。日期 2026-12-14。
> 输入：`design/DECISIONS.md`（UI 设计 v1）、12/14 语音通话里的技术决定。
> 本文是"怎么造"，UI 长什么样以 `design/` 为准。

## 0. 一句话

Captain 是一个**个人用**、**以任务为单位**、**模型无关**的 agent IDE。它由两部分组成：

- **`captaind`**：常驻后台的 daemon（TypeScript/Node），拥有所有 agent 进程（node-pty）、
  SQLite 数据库和唯一的写路径。关掉窗口，agent 继续干活。
- **Captain 应用**：Electron + React，只是 daemon 的一个客户端，通过本地 socket 连接。

任务树是真相源；有一个常驻的协调 agent（Captain）和按需启动的 worker agent。全部 TypeScript。

## 1. 目标与非目标

**目标**

- 取代现在基于 tmux/Herdr + Python CLI 的 Captain，日常能用。
- **关掉应用窗口，agent 继续跑**；重开窗口能接上任何一个终端，看到完整当前屏幕。
- 任务树是唯一真相源；`PLAN.md` 的任务部分由它生成。
- 任务定义和运行（run）分开：同一个任务可以用不同模型、effort 重跑。
- 每条规则有机械检查（沿用旧系统原则），检查放在我们自己的层，不绑 Claude hooks。
- daemon 重启后能自己对账：DB 里的状态和真实进程一致。
- 全部状态可回放（事件日志），可导出到 git。
- **对 agent 友好**：UI 能做的事 CLI 都能做（`--json`、非交互、明确退出码），AI 能完整驱动系统（§10）。

**非目标（v1）**

- 不做产品：不做多用户、账号、云同步、权限系统。只支持 macOS。
- 不做第二个 adapter（只按接口写好 Claude Code 一个）。
- 不做设置 UI：一个配置文件。
- 不存任何 API key：复用 Claude Code 自己的登录。
- **daemon 自身崩溃或升级时 agent 进程不保证存活**，靠 Claude Code 的会话恢复兜底（§7.5）。

**和旧系统原则的偏离：** 旧 Captain 的原则是"无 DB、无 daemon"。这一版两条都破了，这是
有意的：要让 agent 脱离窗口存活，就必须有一个常驻进程持有 pty；有了常驻进程，SQLite 的
并发问题也随之消失（只有它一个 writer）。

## 2. 技术选型

| 层 | 选择 | 理由 / 备注 |
|---|---|---|
| 后台 | `captaind`：Node（固定版本）+ TypeScript | 持有 pty、DB、策略、调度 |
| 外壳 | Electron + TypeScript | Luke 不写 Rust，Tauri 否决 |
| UI | React + Vite + zustand | |
| 终端 | 前端 xterm.js（WebGL renderer）；daemon 端 node-pty + `@xterm/headless` + serialize addon | 输出流**绝不**进 React state |
| 树/图 | React Flow + ELK.js 自动布局 | dagre 备选 |
| 存储 | SQLite（better-sqlite3），WAL | 只在 daemon 里 |
| CLI | `cap`，Node/TypeScript，纯 socket 客户端 | 无原生模块 |
| 协议 | 共享 `protocol` 包，zod schema | daemon、应用、CLI 共用类型 |
| 自启 | launchd（LaunchAgent） | |
| 包管理 / 测试 | pnpm workspace；vitest；Playwright 的 Electron 支持 | |

一个附带的好处：**原生模块（node-pty、better-sqlite3）只存在于 daemon 里**，只需针对 daemon
用的那个 Node 版本编译一次。Electron 和 CLI 都是纯 JS，不碰 electron-rebuild。

## 3. 架构总览

```mermaid
flowchart LR
  subgraph App["Captain 应用（Electron，可随时关）"]
    R[Renderer React<br/>首页/树/详情/计划/Wiki/对话坞]
    EM[Electron main<br/>socket 客户端 + 桥接]
    R <-- contextBridge RPC<br/>+ MessagePort 终端流 --> EM
  end

  subgraph D["captaind（launchd 常驻）"]
    API[Socket 服务<br/>控制通道 + 终端流通道]
    Core[core：命令 / 事件 / 投影]
    Sup[Supervisor<br/>pty + headless xterm]
    Rec[Reconciler]
    Sched[Scheduler]
    Reap[Reaper]
    Pol[Policy]
    AD[Adapters]
  end

  DB[(SQLite<br/>~/.captain/captain.db)]
  LOG[(run 日志<br/>~/.captain/runs/)]
  CLI[cap CLI]
  P1[claude: Captain]
  P2[claude: worker ...]
  Git[(git 快照)]

  EM <-- ~/.captain/captaind.sock --> API
  CLI <-- 同一 socket --> API
  API --> Core --> DB
  Sup --> AD
  Sup -- node-pty --> P1 & P2
  Sup --> LOG
  P1 & P2 -- 调用 --> CLI
  P1 & P2 -- hooks --> CLI
  Core -- export --> Git
```

要点：

1. **daemon 是唯一 writer，core 命令层是唯一写路径。** 每个命令在一个 SQLite 事务里同时追加事件
   和更新当前状态表。没有任何其他进程打开 DB 文件。
2. **Agent 只通过 `cap` CLI 改状态**（通话里的"CLI 是唯一入口"）。`cap` 是一个薄客户端，把命令发给
   daemon。UI 的编辑（拖拽改父节点、改模型）走同一批命令，事件 `actor` 记为 `user`。
3. **Electron 不持有任何状态和进程。** 它可以随时退出、崩溃、升级，对 agent 零影响。
4. 读也走 daemon：应用通过 RPC 查询、通过订阅拿增量事件，不直接读 DB 文件。简单、一致，
   个人数据量下性能足够。

## 4. 代码结构

```
captain-ide/
  packages/
    protocol/    # 消息 schema（zod）、协议版本号、共享类型
    core/        # 纯 TS：schema、迁移、命令、事件、投影、PLAN.md 生成。只被 daemon 使用
    adapters/    # Adapter 接口 + claude-code 实现
    daemon/      # captaind：socket 服务、Supervisor、Reconciler、Scheduler、Reaper、Policy
    cli/         # cap：socket 客户端
    app/         # Electron：main/、preload/、renderer/
  docs/TECH_DESIGN.md
  design/        # UI 设计稿（已存在）
```

`core` 不依赖 daemon 的进程部分，事件回放和命令测试可以直接跑在内存 SQLite 上。

## 5. 数据模型

数据库：`~/.captain/captain.db`。WAL 模式，所有写用 `BEGIN IMMEDIATE`（虽然只有一个进程，
但 daemon 内部有并发的异步处理，事务边界仍要明确）。

### 5.1 事件日志（追加写，永不修改）

```sql
CREATE TABLE events (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts         TEXT NOT NULL,              -- ISO8601 UTC
  actor      TEXT NOT NULL,              -- 'user' | 'captain' | 'run:<id>' | 'system'
  type       TEXT NOT NULL,              -- 'task.created' | 'task.updated' | 'run.started' ...
  entity     TEXT NOT NULL,              -- 'task' | 'run' | 'comment' | 'wiki' | ...
  entity_id  TEXT NOT NULL,
  payload    TEXT NOT NULL,              -- JSON：update 记录 {before, after} 的字段差
  cmd_id     TEXT                        -- 同一命令产生的多条事件共享，用于整体回滚
);
CREATE INDEX events_entity ON events(entity, entity_id, seq);
```

**取舍：不做纯事件溯源。** 当前状态表和事件在同一事务里写，读永远读状态表。事件用于：
历史、审计、回放（`cap replay` 从空库重建状态表，用作测试和修复）、回滚，以及给客户端推增量
（客户端记住自己看到的最后 `seq`，重连时从那里续）。update 事件存 `{before, after}`，
回滚 = 生成反向事件。

**回滚的边界：** 只回滚 Captain 自己的状态（树、字段、评论、wiki 元数据）。已经发生的外部副作用
（git 提交、PR、文件改动）不会被撤销。UI 的回滚按钮要写明这一点。

### 5.2 任务（定义）

```sql
CREATE TABLE tasks (
  id          TEXT PRIMARY KEY,          -- 短 id，如 't_7f3a'
  parent_id   TEXT REFERENCES tasks(id),
  ord         REAL NOT NULL,             -- 兄弟间排序，用小数插入
  title       TEXT NOT NULL,
  brief       TEXT NOT NULL DEFAULT '',  -- 给 agent 的说明（markdown）
  acceptance  TEXT NOT NULL DEFAULT '',  -- 验收标准，verifier 用
  phase       TEXT NOT NULL,             -- 'draft'（计划中）| 'approved' | 'archived'
  state       TEXT NOT NULL,             -- 'todo'|'ready'|'running'|'blocked'|'verify'|'done'|'failed'|'cancelled'
  model       TEXT,                      -- 默认模型，run 可覆盖
  effort      TEXT,
  size        TEXT,                      -- 'S'|'M'|'L'，计划期信息
  wave        INTEGER,                   -- 计划期信息
  lead_run_id TEXT,                      -- 当前负责的 run
  version     INTEGER NOT NULL DEFAULT 0,-- CAS：每次写 +1
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);
CREATE TABLE task_deps (                 -- "A blocks B"
  blocker_id TEXT NOT NULL REFERENCES tasks(id),
  blocked_id TEXT NOT NULL REFERENCES tasks(id),
  PRIMARY KEY (blocker_id, blocked_id)
);
```

- **CAS**：改任务的命令带 `expectVersion`（CLI 默认先读后写，冲突时报错让 agent 重读）。
  只有一个 writer 不代表不需要 CAS：两个 agent 可能基于各自读到的旧值改同一个任务。
- **计划和执行是同一棵树。** 计划期节点 `phase='draft'`，"Approve" 把子树改成 `approved`、
  算出 `ready`，即"物化成任务卡"。不建两套表，自然满足"树是真相源"。
- `ready` 是派生状态：`approved`、所有 blocker 已 `done`、且是叶子（无未完成子任务）。
  由 core 在相关事件后重算，不让任何人直接写。

### 5.3 运行（run）

```sql
CREATE TABLE runs (
  id            TEXT PRIMARY KEY,
  task_id       TEXT REFERENCES tasks(id),  -- Captain 自己的 run 为 NULL
  role          TEXT NOT NULL,              -- 'captain' | 'worker' | 'verifier'
  adapter       TEXT NOT NULL,              -- 'claude-code'
  model         TEXT NOT NULL,
  effort        TEXT,
  cwd           TEXT NOT NULL,
  session_ref   TEXT,                       -- adapter 的会话 id（Claude: --session-id 的 UUID）
  resumed_from  TEXT REFERENCES runs(id),   -- 由会话恢复产生的 run 指向前一个
  pid           INTEGER,
  pgid          INTEGER,
  pid_start     TEXT,                       -- 进程启动时间，防 pid 复用误杀
  daemon_epoch  INTEGER,                    -- 哪一次 daemon 启动 spawn 的
  state         TEXT NOT NULL,              -- 见 §6.1
  confidence    TEXT NOT NULL,              -- 'certain' | 'guessed'
  taken_over    INTEGER NOT NULL DEFAULT 0,
  last_signal   TEXT,                       -- 最近一次确定信号（hook/心跳）
  last_output   TEXT,                       -- 最近一次 pty 输出
  log_path      TEXT NOT NULL,              -- pty 原始输出文件
  tokens_in     INTEGER DEFAULT 0,
  tokens_out    INTEGER DEFAULT 0,
  cost_usd      REAL,                       -- 估算值，见 §8.3
  exit_code     INTEGER,
  started_at    TEXT, ended_at TEXT
);
```

- pty 原始字节**不进 DB**，写到 `~/.captain/runs/<run_id>.log`（带时间戳分块）。
  已结束 run 的"只读回放"就是把这个文件喂给一个只读 xterm。
- 重跑 = 同一 `task_id` 新建一行 run，模型/effort 可以不同。
- `daemon_epoch`：daemon 每次启动在 `meta` 表里自增。对账时用它区分"本次启动的进程"和"上次留下的"。

### 5.4 Needs you（收件箱）

```sql
CREATE TABLE asks (
  id         TEXT PRIMARY KEY,
  task_id    TEXT REFERENCES tasks(id),
  run_id     TEXT REFERENCES runs(id),
  kind       TEXT NOT NULL,     -- 'question' | 'verify_fail' | 'stuck' | 'plan_review' | 'permission' | 'interrupted'
  body       TEXT NOT NULL,
  answer     TEXT,
  state      TEXT NOT NULL,     -- 'open' | 'answered' | 'dismissed'
  created_at TEXT NOT NULL, answered_at TEXT
);
```

首页父任务的徽标（`2 asks you`、`1 FAIL`）= 对子树聚合 `asks.state='open'`，递归 CTE。
回答 `question` 时自动生成一条 wiki 决定记录（§5.6）。

### 5.5 评论（计划评审）

DECISIONS.md 写的是 `PLAN.comments.json` 侧车文件。既然现在有 SQLite，**评论存在 DB 里，
导出快照时写出 `PLAN.comments.json`**，格式保持原设计。

一个关键改动：**锚点挂在树节点的字段上，不挂在 PLAN.md 的文本偏移上。** PLAN.md 是从树生成的，
每次重新生成文本都会变，按文件偏移锚定一定会漂。锚点 = `(task_id, field, quote, prefix, suffix)`，
渲染时在该字段内模糊匹配；匹配不到就标为"孤儿评论"显示在节点侧边，不静默丢弃。

```sql
CREATE TABLE comment_threads (
  id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
  field TEXT NOT NULL,            -- 'title' | 'brief' | 'acceptance' | 'plan_note'
  quote TEXT NOT NULL, prefix TEXT, suffix TEXT,
  state TEXT NOT NULL,            -- 'open' | 'resolved' | 'orphaned'
  created_at TEXT NOT NULL
);
CREATE TABLE comments (
  id TEXT PRIMARY KEY, thread_id TEXT NOT NULL REFERENCES comment_threads(id),
  author TEXT NOT NULL, body TEXT NOT NULL, created_at TEXT NOT NULL
);
```

"批准时未解决的评论移到对应任务"自然成立：评论本来就挂在任务上。

### 5.6 Wiki 与产物

```sql
CREATE TABLE wiki_pages (
  id TEXT PRIMARY KEY, slug TEXT UNIQUE NOT NULL, title TEXT NOT NULL,
  kind TEXT NOT NULL,             -- 'doc' | 'decision' | 'report' | 'digest'
  body TEXT NOT NULL,             -- markdown
  state TEXT NOT NULL,            -- 'current' | 'superseded'
  superseded_by TEXT REFERENCES wiki_pages(id), superseded_reason TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE artifacts (          -- PR、计划、报告、证据
  id TEXT PRIMARY KEY, kind TEXT NOT NULL,   -- 'pr' | 'plan' | 'report' | 'wiki' | 'evidence'
  ref TEXT NOT NULL,              -- URL、路径或 wiki_pages.id
  title TEXT, created_at TEXT NOT NULL
);
CREATE TABLE links (              -- 双向链接：任务 ↔ wiki/产物
  task_id TEXT NOT NULL REFERENCES tasks(id),
  target_kind TEXT NOT NULL, target_id TEXT NOT NULL,
  PRIMARY KEY (task_id, target_kind, target_id)
);
CREATE VIRTUAL TABLE wiki_fts USING fts5(title, body, content='wiki_pages');
```

被取代的文档仍可搜索（FTS 不过滤 state），UI 上灰显并指向替代者。

### 5.7 git 快照

`cap export`（以及每次 checkpoint 时自动）把以下内容写到快照目录：

- `tasks.json`（整棵树，稳定排序，便于 diff）
- `PLAN.tree.json` + 生成的 `PLAN.md`（每个顶层任务一份）
- `PLAN.comments.json`
- `wiki/*.md`（带 front matter：state、superseded_by、links）

不导出 events 表（太大、太吵）；它在 DB 里，由 Time Machine 之类的备份兜底。另外 daemon 每天
用 SQLite 的 `VACUUM INTO` 留一份 DB 备份。**快照放哪、是否自动 commit** 见开放问题 Q2。

## 6. 进程生命周期（agent）

### 6.1 Run 状态机

```
queued → starting → working ⇄ idle → exited(done|failed)
                       │        │
                       └→ stuck ←┘      killed / interrupted（daemon 重启时发现进程已死）
```

| 状态 | 进入条件 | 置信度 |
|---|---|---|
| starting | pty 已 spawn，未收到 SessionStart hook | guessed |
| working | UserPromptSubmit hook；或 pty 有持续输出 | certain / guessed |
| idle | **Stop hook**（确定）；或回退启发式：N 秒无输出 + 末屏像提示符 + CPU 低 | certain / guessed |
| waiting_permission | Notification hook（`permission_prompt`），同时生成 `asks(kind='permission')` | certain |
| stuck | Reaper 判定（§6.3） | guessed |
| exited | pty `onExit` | certain |
| interrupted | 对账发现 DB 说在跑但进程不在 | certain |

**置信度是一等字段。** UI 对 `guessed` 状态用虚线/斜体，让人知道这是猜的。

启发式里"末屏像提示符"读的是 daemon 端 headless xterm 的当前屏幕（§7.4），而不是原始字节流，
这样不用自己解析 ANSI。

### 6.2 Spawn / send / kill

- Spawn：Supervisor 调 adapter 得到 `{file, args, env, cwd}` → `pty.spawn`。注入环境变量
  `CAPTAIN_RUN_ID`、`CAPTAIN_TASK_ID`、`CAPTAIN_SOCK`，`PATH` 前置 `cap`。
  node-pty 会让子进程成为新会话的 leader，记录 `pid`、`pgid`、`pid_start`（`ps -o lstart=`）。
  同时写 `~/.captain/runs/<run_id>.pid`，供对账时发现 DB 外的孤儿。
- 输出：pty `onData` → (1) 追加到 run 的 log 文件；(2) 写入该 run 的 headless xterm；
  (3) 推给所有已 attach 的客户端；(4) 更新内存 `last_output`（每 5 秒刷一次 DB）。
- Send（"给 agent 发消息"）：adapter 决定编码。Claude Code：bracketed paste 写入 pty 再回车。
  **agent 正在 working 时排队，等 Stop 后再投**，除非用户选"立即打断"。
- Take over（"接管终端"）：客户端键盘直接写 pty；run 标 `taken_over=1`，期间 Scheduler/Reaper
  不碰它。客户端断开不会自动取消接管，需要显式"交还"（防止窗口一关 Scheduler 就往里塞消息）。
- Kill：adapter 的优雅退出（Claude：`/exit`），5 秒后对进程组 SIGTERM，再 5 秒 SIGKILL。

### 6.3 Reaper（卡死检测）

每 60 秒一轮，只看同时满足的 run：`confidence='guessed'`、`last_signal` 超过 10 分钟、看起来空闲
（无输出 > 2 分钟）。对它们：

1. 发一条心跳请求（通过 send 投一句固定文本，要求 agent 运行 `cap heartbeat`）。
2. 5 分钟内没有 `cap heartbeat` → 标 `stuck`，生成 `asks(kind='stuck')`。

`certain` 的 run 不打扰。心跳请求会进入 agent 的对话上下文，这是代价，所以只对"不确定 + 像空闲"的发。

## 7. captaind：daemon 生命周期

### 7.1 启动与单实例

- launchd LaunchAgent：`~/Library/LaunchAgents/dev.captain.daemon.plist`，`RunAtLoad=true`，
  `KeepAlive={SuccessfulExit: false}`（崩溃自动拉起，正常退出不拉），`ThrottleInterval=5`，
  stdout/stderr 写 `~/.captain/logs/`。`ProcessType=Interactive` 避免被 App Nap 降频。
- `cap daemon install | uninstall | start | stop | restart | status` 管理 plist 和 `launchctl`
  （`bootstrap gui/$UID`、`kickstart -k`、`bootout`）。
- 单实例：启动时 `flock` 住 `~/.captain/captaind.lock`；拿不到就退出码 0（防止 launchd 和手动
  启动打架）。拿到后再删掉残留 socket 文件并 bind。
- Electron 启动时连 socket；连不上就调用 `launchctl kickstart`，等 3 秒再连，还不行就在 UI 上
  显示"daemon 未运行"和日志路径。CLI 同理，但不自动拉起，只报错。
- **运行时**：daemon 不用系统 Node（Homebrew 升级会换 ABI，原生模块直接坏）。安装时下载固定版本的
  Node 到 `~/.captain/runtime/node-vXX/`，plist 指向它，native 模块针对它编译。

### 7.2 启动顺序

1. 拿锁 → 打开 DB → 跑迁移（迁移前自动 `VACUUM INTO` 备份）。
2. `daemon_epoch += 1`。
3. **对账**（§7.3），完成前 socket 只接受 `status` 请求。
4. 启动 Scheduler、Reaper。
5. 开放 socket。

### 7.3 对账（Reconciler）

1. 读出所有 `state ∉ {exited, killed, interrupted}` 的 run。它们一定来自之前的 epoch（本次还没 spawn 过）。
2. 对每个：检查 `pid` 存活且 `pid_start` 匹配。
   - **存活**：daemon 已经没有它的 pty 主端，无法重新接上（Node 里没有把 pty fd 交接给新进程的
     实用办法）。→ 对 `pgid` SIGTERM/SIGKILL，标 `interrupted`。
   - **不存活** → 标 `interrupted`。
3. 扫描 `~/.captain/runs/*.pid`，DB 里没有对应活跃 run 的进程 → 校验 `pid_start` 后杀。
4. 恢复（§7.5）。
5. 写 `system.reconciled` 事件，把摘要发给 Captain 作为第一条消息，例如：
   "daemon 重启：3 个 run 中断，已恢复 Captain 和 2 个 worker 的会话，1 个需要你确认"。

正常情况（daemon 一直活着，只是窗口关了又开）不触发对账：客户端重连后直接 attach。

### 7.4 终端：scrollback 与重连

问题：Claude Code 是全屏 TUI，大量光标移动和重绘。把日志尾部原样重放到新 xterm，常常得到一屏乱码。

方案：daemon 为每个活跃 run 维护一个 `@xterm/headless` 实例（同样的行列数），所有 pty 输出同时
写进去。客户端 attach 时：

1. daemon 用 serialize addon 把 headless 终端当前状态（屏幕 + 最近 N 行 scrollback，默认 5000）
   序列化成一段 ANSI 字符串，作为第一帧发出。
2. 之后转发实时字节流。两者之间用 run 内部的字节序号对齐，避免重复或丢失。
3. 窗口大小：pty 尺寸跟随"最后一个获得焦点的客户端"；改尺寸时 headless 也 resize。

代价：每个活跃 run 多一个 headless 终端的内存（几 MB）和 CPU 解析。个人场景下几个到十几个 run 可以接受，M0 实测。
已结束的 run 用 log 文件完整回放（离线，不需要 headless）。

### 7.5 daemon 崩溃与会话恢复（兜底）

daemon 是 pty 主端的持有者。daemon 进程一死，所有 pty 主端关闭，agent 收到 SIGHUP，一般会退出。
这是本架构里 agent 唯一会"被动死掉"的情形。兜底：

- launchd 5 秒内拉起 daemon → 对账（§7.3）把它们标 `interrupted`。
- 对 adapter 支持 resume 的 run，新建一个 `resumed_from` 指向原 run 的 run，用
  `claude --resume <session_ref>` 起进程：
  - Captain：总是自动恢复。
  - worker：被中断时处于 `idle`/`waiting_permission` 的自动恢复（没有进行中的工具调用，无损）；
    处于 `working` 的也自动恢复，但发一条固定消息"你的进程被中断，上一步工具调用可能没完成，
    先检查工作区状态再继续"，并在 Needs you 里留一条 `interrupted` 提示，供 Luke 留意。
- 如果 1 分钟内 daemon 连续崩溃 3 次，停止自动恢复（防止崩溃循环里不停 spawn），只标记，等人处理。

### 7.6 daemon 升级（agent 在跑时）

现实约束：**替换 daemon 进程 = 关掉所有 pty 主端**。Node 没有可靠的跨进程交接 pty fd 的方式，
所以"热升级不打断 agent"在 v1 做不到。方案是**排空后升级（drain）**：

1. `cap daemon upgrade`（或应用里的按钮）把 daemon 置为 `draining`：Scheduler 停止派新活；
   新消息排队。
2. 等所有 run 进入 `idle` / `waiting_permission` / `exited`（Stop hook 确定）。超时（默认 30 分钟）
   后提示用户：继续等、强制升级、或取消。
3. 对每个 idle run 记录"升级中断"并优雅退出，daemon 退出码 0。
4. 安装新版本（替换 `~/.captain/daemon/` 目录，原子 rename），`launchctl kickstart` 启动新 daemon。
5. 新 daemon 对账，把这些 run 用 `--resume` 恢复。因为它们都在 idle，恢复是无损的。

后续如果 drain 太痛（比如经常有长时间 working 的 run），再考虑把 daemon 拆成两层：一个极小、几乎不改的
`ptyd`（只管 spawn、持有 pty、记日志、转发字节）和一个可随意升级的逻辑 daemon。v1 不做，因为它把
最复杂的进程间协议提前了。

### 7.7 版本不匹配

- `protocol` 包有一个整数 `PROTOCOL_VERSION`。客户端连接后第一条消息是
  `hello {client: 'app'|'cli', clientVersion, protocolVersion}`；daemon 回 `welcome {daemonVersion,
  protocolVersion, minClientProtocol}` 或 `reject {reason}`。
- 规则：协议只做向后兼容的增量（新字段可选、新方法新增）。不兼容的改动才升 `PROTOCOL_VERSION`。
- 应用比 daemon 新：提示"daemon 版本旧，升级？"→ 走 §7.6 的 drain 升级。应用比 daemon 旧：
  只读模式 + 提示更新应用。
- CLI 由 daemon 自己的安装目录提供（agent 的 `PATH` 指向 daemon 目录里的 `cap`），所以 agent 用的 CLI
  永远和 daemon 同版本，不会出现 agent 侧版本不匹配。
- DB 迁移只由 daemon 在启动时执行，只向前；迁移前自动备份。降级 daemon 时若 DB schema 版本更高，
  拒绝启动并给出备份文件路径。

## 8. Adapter

### 8.1 接口

```ts
export type Confidence = 'certain' | 'guessed';

export interface SpawnSpec {
  runId: string;
  role: 'captain' | 'worker' | 'verifier';
  brief: string;              // 首条消息
  model: string;
  effort?: string;
  cwd: string;
  resume?: { sessionRef: string; note?: string };
  policy: RunPolicy;          // 来自策略层：禁用的工具、权限模式等
}

export interface LaunchPlan {   // adapter 只算"怎么启动"，真正 spawn 在 Supervisor
  file: string; args: string[]; env: Record<string, string>;
  sessionRef: string;           // 预先分配，写进 runs.session_ref
  setupFiles?: { path: string; content: string }[];  // 如每个 run 的 hooks settings 文件
}

export interface StatusReading { state: RunState; confidence: Confidence; detail?: string }

export interface Adapter {
  id: string;                                       // 'claude-code'
  capabilities: {
    resume: boolean; idleSignal: 'hook' | 'heuristic';
    toolDeny: boolean; costSource: 'transcript' | 'stream' | 'none';
  };
  plan(spec: SpawnSpec): Promise<LaunchPlan>;
  encodeMessage(text: string): string;                          // 写入 pty 的字节
  gracefulExit(): string;                                       // 如 '/exit\r'
  onSignal(ev: HookEvent, run: Run): StatusReading | null;      // hook/CLI 信号 → 状态
  guessStatus(run: Run, screen: ScreenProbe): StatusReading;    // 无信号时的启发式
  readCost(run: Run): Promise<{ tokensIn: number; tokensOut: number; usd?: number } | null>;
}
```

和通话里的 `spawn/send/status/kill/cost` 一一对应，但把"真正操作进程"收回到 Supervisor：
adapter 只负责翻译（命令行怎么拼、消息怎么编码、信号怎么解释）。pty 管理、日志、headless 终端、
对账只写一份，第二个 adapter 只需实现翻译层。

### 8.2 Claude Code 实现

启动：

```
claude --session-id <uuid> --model <m> --effort <e> \
       --settings ~/.captain/runs/<run_id>.settings.json \
       [--disallowedTools ...] [--append-system-prompt-file <角色提示>] \
       "<brief>"
```

恢复：`claude --resume <uuid> --settings ... "<恢复说明>"`。

**Hook 安装：** 每个 run 生成一个 settings 文件经 `--settings` 传入，配置 `SessionStart`、
`UserPromptSubmit`、`Stop`、`Notification`、`SessionEnd`，都调用 `cap hook <event>`（读 stdin
的 JSON，带上 `CAPTAIN_RUN_ID`）。不改用户的 `~/.claude/settings.json`，Captain 之外的 Claude 用法
不受影响。（`--settings` 追加 hooks 是否和用户已有 hooks 合并而不是覆盖，需要 M0 实测；不行就退回写
项目级 `.claude/settings.local.json`。）

- **idle 信号**：Stop hook，确定。
- **权限等待**：Notification hook，matcher `permission_prompt`；`idle_prompt` 作为第二个 idle 信号。
- **会话结束**：SessionEnd hook + pty onExit 双保险。
- `cap hook` 必须快且永不失败：连不上 daemon 时静默退出码 0，超时 1 秒，不阻塞 agent。

### 8.3 成本

通话里说"用 JSON stream 拿成本"。这里有个**冲突**：`--output-format stream-json` 只在 `-p`（无界面）
模式下可用；而设计要求 worker 终端可交互、可接管，必须是交互式 TUI。两者不能同时有。

v1：**所有 run 都用交互式 TUI**；每次 Stop hook 时从 hook 给的 `transcript_path`（会话 JSONL）累加
`usage` 得到 token 数，按配置里的价格表估算美元，UI 标"估算"。以后如果要做无界面批量 run
（比如 verifier），给 adapter 加 headless 模式用 stream-json，那时成本是 `certain`。

## 9. IPC

### 9.1 Socket 协议（daemon ↔ 应用 / CLI）

- Unix domain socket `~/.captain/captaind.sock`，文件权限 0600，目录 0700。
- 每条连接以 `hello/welcome` 握手（§7.7）开始，之后分两种模式：
  - **控制连接**：长度前缀的 JSON 帧。消息类型：`req {id, method, params}` / `res {id, ok, result|error}` /
    `sub {topics, sinceSeq}` / `evt {seq, event}`。方法表在 `protocol` 包里用 zod 定义。
  - **终端连接**：`attach {runId, cols, rows}` 之后切换为二进制帧：`[type:u8][len:u32][bytes]`，
    type 区分 snapshot / output / input / resize / detach。每个打开的终端一条连接，互不阻塞。
- 背压：某个终端连接写缓冲超过阈值时，daemon 不暂停 pty（会拖慢 agent），而是丢弃该客户端的
  后续帧并标记"落后"，客户端收到后重新 attach 拿新快照。agent 不受慢客户端影响。
- 认证：靠 socket 文件权限（同一 macOS 用户）。agent 发来的请求带 `CAPTAIN_RUN_ID`，daemon 校验
  run 存在且处于活跃状态。个人工具不做更多。

### 9.2 Electron 内部

- `contextIsolation: true`、`nodeIntegration: false`。Electron main 持有到 daemon 的连接，preload
  暴露类型化 API：`rpc.call(method, params)`、`events.subscribe(topics)`、`terminal.open(runId)`。
- 终端：main 为每个打开的终端建一条 daemon 终端连接 + 一个 `MessageChannelMain`，把 port 交给
  renderer；字节从 socket 直接转到 port，再到 `xterm.write()`，不经过 React、不经过事件总线。
- 事件：renderer 用 zustand 存视图状态，订阅的是增量事件；重连时带 `sinceSeq` 续上，daemon 从
  events 表补发。

### 9.3 CLI

`cap` 是纯 socket 客户端，无原生模块，冷启动目标 < 100ms（M0 实测，必要时 esbuild 打成单文件）。
daemon 不在时，除 `hook *`（静默成功）外全部以退出码 6 失败。完整设计见 §10。

## 10. CLI：给 AI 用的完整控制面

要求：**UI 能做的事，CLI 都能做**，让 Captain、其他 agent、或外部的一个 Claude 会话能完整驱动系统。

### 10.1 一张方法表，三个入口

- `protocol` 包里有**唯一一张方法表**：每个方法 = 名字 + zod 参数 schema + zod 结果 schema + 所需权限
  + 是否会改状态。daemon 按它分发；Electron 的 `rpc.call` 和 `cap` 都只能调表里的方法。
- `cap` 的子命令**从方法表生成**（名字、参数、帮助文本、示例），不手写。新加一个 UI 功能就必须先在
  表里加方法，CLI 自动就有了。
- 机械检查（沿用"每条规则有检查"原则）：CI 里一个测试遍历方法表，断言每个方法都有 CLI 动词、都有
  至少一个示例；renderer 代码里禁止直接 `ipcRenderer`，只能经 `rpc.call`（lint 规则）。这样就不会出现
  "只有 UI 能做"的功能。
- 唯一例外：拖拽、布局这类纯视图操作（节点坐标、面板宽度）不进方法表。它们不是系统状态。

### 10.2 命令形式

`cap <名词> <动词> [位置参数] [--选项]`。名词：`task`、`plan`、`run`、`ask`、`comment`、`wiki`、
`artifact`、`captain`、`events`、`daemon`、`schema`。例如：

```
cap task new "Add login page" --parent t_7f3a --model sonnet --brief-file brief.md
cap task set t_9c1d --state verify --expect-version 7
cap task tree t_7f3a --json                 # 子树，含派生状态和徽标
cap plan approve t_7f3a --dry-run           # 只校验，返回会产生的事件
cap run start t_9c1d --model opus --effort high
cap run send r_42 --text "先跑测试再改"     # working 时排队
cap run screen r_42 --json                  # 该 run 当前屏幕文本（来自 headless 终端）
cap run wait r_42 --until idle --timeout 10m
cap ask list --open --json
cap ask answer a_13 --text "用 Postgres"    # 自动生成 wiki 决定
cap events tail --since 1200 --follow --json  # JSONL 事件流
cap call task.update --params '{"id":"t_9c1d","title":"..."}'   # 直调任意方法的逃生口
```

### 10.3 对 AI 友好的约定

| 约定 | 做法 |
|---|---|
| 结构化输出 | 每个命令支持 `--json`。daemon 给 agent 注入 `CAP_OUTPUT=json`，agent 默认拿 JSON。JSON 统一信封：`{ok, data}` 或 `{ok:false, error:{code, message, hint}}` |
| 非交互 | 永不弹提示、永不读 TTY。破坏性操作（删子树、kill、回滚）需要 `--yes`，没有就以退出码 2 失败并在 `hint` 里说明 |
| 明确的退出码 | 0 成功；2 用法错误；3 找不到；4 CAS 冲突（附当前 version）；5 权限不允许；6 daemon 不可用；7 校验失败（附具体字段）；8 超时 |
| 幂等 | 所有改状态的命令接受 `--idempotency-key`（存进 `events.cmd_id`）；同 key 重放返回第一次的结果。另外"设成已经是的值"、"done 一个已 done 的任务"都是成功的 no-op |
| 预演 | 改状态的命令都支持 `--dry-run`，返回将产生的事件和校验结果，不写库 |
| 自描述 | `cap schema --json` 输出整张方法表的 JSON Schema（zod 转）；`cap <cmd> --help` 带示例；`cap help --json` 列出所有动词和权限要求 |
| 不用轮询 | `cap run wait`、`cap ask wait`、`cap events tail --follow` 都是 daemon 端长连接，agent 不需要 sleep 循环 |
| 大输入 | 长文本参数都有 `--xxx-file`，`-` 表示 stdin |
| 稳定 id | 短 id 带类型前缀（`t_`、`r_`、`a_`、`w_`），人和 agent 都好引用 |

### 10.4 身份与权限护栏

每个请求带一个 actor。daemon 给它 spawn 的进程注入 `CAPTAIN_RUN_ID`，`cap` 自动带上；daemon 由此查到
角色和所属任务。没有 run id 的请求视为 `user`（Luke 本人，或 Luke 自己开的外部 Claude 会话）。

| 动作 | worker | verifier | captain | user / 外部会话 |
|---|---|---|---|---|
| 读任何东西（task/run/screen/events/wiki） | ✓ | ✓ | ✓ | ✓ |
| 改**自己任务**的状态、证据、日志；提问（`ask new`） | ✓ | — | ✓ | ✓ |
| 在自己任务下建子任务 | ✓（`phase=draft`，需 Captain 或用户批准） | — | ✓ | ✓ |
| 改**别人的任务** | ✗ | ✗ | ✓ | ✓ |
| 判定验收（`verify pass/fail`） | ✗ | ✓（仅目标任务） | ✗ | ✓ |
| 启动/停止/发消息给其他 run | ✗ | ✗ | ✓（仅 worker/verifier） | ✓ |
| 批准计划（`plan approve`） | ✗ | ✗ | ✗ | ✓ |
| 回答问用户的 ask | ✗ | ✗ | ✗ | ✓ |
| 接管终端、回滚、`daemon *` | ✗ | ✗ | ✗ | ✓ |

另外的硬限制（配置里可调）：agent 发起的 spawn 每分钟上限、任务树最大深度、单个 agent 能建的子任务数上限，
防止 agent 递归拆任务或疯狂起进程把机器和额度吃光。所有命令都以 actor 记进事件表，
`cap events --actor r_42` 能查任何 agent 做过什么。

**诚实说明：这些护栏防的是失误，不防恶意。** socket 对同一 macOS 用户的所有进程开放，一个 agent 只要
`unset CAPTAIN_RUN_ID` 或自己连 socket，就能以 `user` 身份做任何事。要真正防住，需要 daemon 校验
对端进程（macOS 的 `LOCAL_PEERPID` 拿到调用方 pid，再沿父进程链查是否属于某个 run）。Node 没有现成 API，
要写一个小的原生扩展。v1 不做，记为风险 R10；如果将来会让不完全信任的 agent 跑在这台机器上，这一步是必需的。

### 10.5 `cap` 是怎么暴露给 agent 的

- daemon spawn 的 agent：`PATH` 里有 daemon 目录下的 `cap`（与 daemon 同版本），角色提示里写明
  "用 `cap help --json` 查可用命令"。
- 外部 Claude 会话：`cap daemon install` 时把 `cap` 链接到 `~/.local/bin`；可选生成一个 Claude Code
  skill（`SKILL.md` 简述命令和护栏），让任意 Claude 会话知道怎么用。
- 以后可以把同一张方法表暴露成 MCP server（方法 → MCP tool，schema 现成），让不在这台机器 shell 里的
  agent 也能驱动 Captain。v1 不做，但方法表的设计不挡这条路。

## 11. Captain（协调 agent）

- 一个 `role='captain'` 的长寿 run，在 daemon 里，和窗口无关。交互式 Claude Code，
  `--disallowedTools Edit Write NotebookEdit`（机械地保证"只协调不实现"，替代旧的 delegation guard
  hook），通过 `cap` 管理任务。
- **对话坞 v1 就是这个 run 的终端**，停靠在任务列表下方。做成聊天气泡需要结构化输出（headless 模式），
  和"可接管终端"冲突，v1 不做（见 R2）。
- Checkpoint：每 ~2 小时或上下文使用超过阈值，Captain 运行 `cap checkpoint`：写 digest（树摘要 +
  未决问题 + 最近决定）到 wiki、导出快照；Supervisor 用 `cap prime` 的输出作为 brief 起新的 Captain
  会话，旧会话优雅退出。
- 窗口关着时 Captain 照常工作；需要人的事进 `asks`，可选用 macOS 通知（daemon 调 `osascript`）提醒。

## 12. 策略层（机械检查）

旧系统的检查在 Claude hooks 里。新设计按"能不能在 agent 外部检查"分两类：

| 规则 | 放在哪 | 机制 |
|---|---|---|
| Captain 不写代码 | adapter 启动参数 | `--disallowedTools`；adapter 不支持则退化为 Stop 时检查 git diff 并报警 |
| 计划校验（无环、叶子有 brief/验收、模型合法） | core 命令 `plan.approve` | 校验不过拒绝事务 |
| 状态转移合法（如未 verify 不能 done） | core 命令 | 同上 |
| PR 自动挂到任务 | daemon 的 Stop 处理器 | 从该 run 本轮输出/`last_assistant_message` 提取 PR URL → `artifacts` + `links` |
| 回复风格检查 | Stop 处理器 | 检查 `last_assistant_message`，不合格生成提醒（不阻断） |
| 危险命令拦截 | **仍需 agent 内部 hook** | 事前拦截某个工具调用只能在 agent 内做，外部只能事后发现 |

结论：大部分规则能移出来，但"事前拦截"本质上移不出来。策略定义放在我们这里（`policies.ts`），
adapter 负责翻译成该 agent 的原生机制（PreToolUse hook 也通过 `cap hook` 回调到 daemon 判断）。

## 13. Scheduler

- 每当有 `task.*` 或 `run.exited` 事件，重算 `ready` 集合。
- 排序：叶子优先、wave 小的优先、关键路径优先；在并发上限（配置，默认 3）内派发。
- 派发 = 建 run → Supervisor spawn，brief 由 `cap prime <task>` 生成（任务说明 + 验收 + 父任务上下文 + 相关 wiki）。
- worker 完成后 `cap verify` → 起一个 verifier run（便宜模型）检查验收；FAIL 生成 `asks(kind='verify_fail')`。
- `draining` 状态下不派发。可在配置里整体关掉（手动模式），M1 就是手动模式。

## 14. 配置

`~/.captain/config.json`（zod 校验，报错具体到字段；daemon 监听文件变化热加载非结构性字段）：

```json
{
  "workspace": "~/repos/my-project",
  "claude": { "bin": "/opt/homebrew/bin/claude", "defaultModel": "opus", "defaultEffort": "high" },
  "scheduler": { "enabled": false, "maxWorkers": 3 },
  "reaper": { "uncertainAfterMin": 10, "idleAfterMin": 2, "heartbeatTimeoutMin": 5 },
  "captain": { "checkpointEveryMin": 120 },
  "terminal": { "scrollbackLines": 5000 },
  "upgrade": { "drainTimeoutMin": 30 },
  "prices": { "opus": { "inPerMTok": 0, "outPerMTok": 0 } },
  "snapshot": { "dir": ".captain/snapshot", "autoCommit": false }
}
```

价格表手填（写死会过期）。daemon 通过 launchd 启动时没有用户 shell 的 `PATH`，所以 `claude.bin`
必须是绝对路径；安装时 `cap daemon install` 用 `which claude` 填好，并把用户 shell 的 `PATH`
记进 plist 的 `EnvironmentVariables`（agent 要用 git、gh、node 等）。

## 15. 里程碑（先做最小能用的）

每个里程碑结束时，Luke 用它干一天真活；替代不了旧系统的部分就不往下走。

**M0 · 骨架与风险验证（3–4 天）**
pnpm workspace；daemon 用固定 Node 跑 node-pty + better-sqlite3 + 迁移；launchd plist 安装/拉起/崩溃重启；
socket 握手；`cap` 冷启动；Electron 窗口里一个 xterm attach 到 daemon 里的 `claude`，关窗再开能看到
正确屏幕。**实测**：`--settings` 注入 hooks、Stop hook 稳定性、transcript 里 usage 字段、headless xterm
序列化 Claude TUI 的效果、kill daemon 后 `--resume` 恢复。任何一项不成立先改设计。

**M1 · 最小闭环（约 1 周）**
core：tasks / runs / events，命令 `task new/set/child/done/log`、CAS。
Claude adapter：spawn / send / kill / Stop hook 状态。对账 + 会话恢复。
方法表 + 生成的 `cap`（`--json`、退出码、`--dry-run`、`schema`）从第一天就是控制面；护栏表先实现 worker/captain/user 三档。
UI：首页平铺顶层任务 + 任务详情页（可交互终端、消息/接管两种模式、已结束 run 回放）。配置文件。手动派发。
→ 能手动建任务、点 Run、关窗口、过会儿再开看到它干完、daemon 被 kill 后自动恢复。

**M2 · Captain + Needs you（约 1 周）**
Captain 长寿 run + 对话坞；`asks` 收件箱；Reaper；成本估算；checkpoint/prime；决定自动入 wiki（只存不做 UI）。
→ 到这里应该能替代旧 Captain 的日常用法。

**M3 · 任务树视图（约 1 周）**
React Flow + ELK；父任务双击打开树（运行态）；徽标聚合；Scheduler 自动派叶子；verifier。

**M4 · 计划评审**
可编辑计划树（模型/effort、右键菜单、拖拽改父）；生成 PLAN.md；锚定评论；Approve 物化。

**M5 · Wiki 与产物**
Wiki 页面、FTS、superseded；产物面板按类型分组；git 快照导出。

**M6 · 加固**
可选：把方法表暴露成 MCP server；对端进程校验（R10）。drain 升级流程做完整（M1 先手动）；回滚 UI；第二个 adapter（验证接口是否真的模型无关）；
视情况拆 `ptyd`（§7.6）。

## 16. 风险与开放问题（诚实版）

**R1 · daemon 是新的单点。** 窗口关闭不再影响 agent，但 daemon 崩溃或升级仍会打断所有 agent。
会话恢复能接上对话，进行中的工具调用会丢。升级用 drain 规避，崩溃只能靠 daemon 本身稳定：
daemon 里不要放重活（PLAN.md 生成、快照导出等用 worker_threads 或子进程），所有异步回调兜底 catch，
未捕获异常记录后再退出让 launchd 重启。开发 Captain 自身时 daemon 会频繁重启，这期间要习惯 drain。

**R2 · 交互式 TUI 和结构化输出二选一。** 可接管的终端、精确成本、聊天气泡式对话坞三者不能兼得。
v1 选终端；成本是估算；对话坞是终端。如果 Luke 心里的对话坞是聊天气泡，这里需要重新讨论。

**R3 · 依赖 Claude Code 的非稳定接口。** hooks 的 JSON 字段、transcript JSONL 格式、TUI 外观都可能随版本变。
缓解：所有解析集中在 adapter 里，zod 校验，解析失败时状态降为 `guessed` 而不是崩；M0 写契约测试，
升级 Claude Code 后先跑。

**R4 · headless xterm 重建屏幕不一定完美。** 序列化 + 重放在大多数情况下正确，但个别转义序列
（同步输出模式、某些 OSC）可能有偏差。最坏情况：重连后屏幕有残影，按一下"重绘"（给 pty 发一个
resize 让 TUI 自己重画）即可。

**R5 · launchd 环境和交互式 shell 不同。** PATH、locale、钥匙串访问都可能不一样。Claude Code 的登录
凭据在钥匙串里，launchd 启动的 LaunchAgent 属于用户 GUI 会话，通常能访问，但需要 M0 验证；
如果需要重新登录，就得在某个 agent 终端里手动登录一次。

**R6 · "模型无关"在 v1 是未验证的。** 只有一个实现时设计的接口几乎一定带 Claude 的形状（会话 id、
hooks、斜杠命令）。第二个 adapter 来时接口会改，别把 v1 当作已经模型无关。

**R7 · 回滚不是时光机。** 只回滚 Captain 自己的状态，不回滚代码和外部世界。

**R8 · 范围。** 加了 daemon 之后工作量又多了一块（launchd、协议、版本、drain、重连）。估计 M0–M2
约 3 周全职量才能替代旧系统。建议 M2 之前新旧系统并行用，M2 达不到替代就停下来重新评估，而不是继续
堆功能。

**R9 · Claude Code 自身在长出类似能力**（例如 `claude agents` 的后台会话视图）。M0 时看一眼，
有些东西也许可以借用而不是重造。

**R10 · CLI 护栏不是安全边界。** 见 §10.4：身份来自环境变量，任何本机进程都能冒充用户。对"自己的 agent
犯错"足够，对"不可信的 agent"不够。

**开放问题**

- Q1：daemon 是否值得在 M6 之前就拆出 `ptyd`？取决于 drain 升级在实际开发中有多痛。
- Q2：快照放哪：工作仓库的单独分支、单独的状态仓库，还是只在 checkpoint 时手动 commit？
  我倾向单独的状态仓库（避免在工作仓库里制造噪音）。
- Q3：一个 daemon/DB 管多个工作区（仓库），还是一个工作区一个？v1 假设一个 daemon 管多个工作区，
  task 上带 `workspace` 字段（待补进 schema）。
- Q4：旧 Captain 的任务 JSON 要不要迁移？要的话写一次性 `cap import-legacy`。
