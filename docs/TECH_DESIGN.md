# Captain 技术方案（v0.3 草稿）

> **历史设计记录，不是现状。** 现在的架构看 [`ARCHITECTURE.md`](ARCHITECTURE.md)。12/19 起后台和命令行换成了 Rust，Electron 和 TUI 已去掉。
> 这里留着是因为代码注释引用它的章节号（`§x.y`）；不要改章节号。

> 状态：草稿 v0.3（v0.2 吸收了 5 个方向的 review，见 §25；v0.3 吸收了 SOLID 和安全 review，并加了 curl 安装、浏览器版、任务清理，见 §26），内嵌浏览器（§20）、模型实验（§21）在 v0.3 合并后加入。待 Luke review。日期 2026-12-14。
> 输入：`design/DECISIONS.md`（UI 设计 v1）、12/14 语音通话里的技术决定。
> 本文是"怎么造"，UI 长什么样以 `design/` 为准。

## 0. 一句话

Captain 是一个**个人用**、**以任务为单位**、**模型无关**的 agent IDE。它由两部分组成：

- **`captaind`**：常驻后台的 daemon（TypeScript/Node），拥有所有 agent 进程（node-pty）、
  SQLite 数据库和唯一的写路径。关掉窗口，agent 继续干活。
- **Captain 界面**：一套 React 前端，两种外壳：Electron 桌面版和浏览器版（daemon 在 127.0.0.1 上提供）。都只是 daemon 的客户端。
  两种都用不了时，`capi` CLI 本身就是完整的终端界面（§7.8）。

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
- **感知外部事件**：轮询 GitHub PR 等外部状态，变化转成内部事件；任务声明订阅，daemon 用代码匹配并直接执行动作（改状态、唤醒负责的 agent、进 Needs you），LLM 不在路由路径上（§14）。
- **轻量读代码**：只读查看、git / PR diff（含 PR 版本之间对比）、跳转到定义和引用，不做重 IDE（§19）。
- **公司电脑也能装**：`curl … | sh` 装到用户目录，不用 DMG、不要管理员权限（§7.8）。
- **可扩展的 Dashboard**：一个专门的面板，Luke 或 agent 能自由接入服务的 metrics、日志等外部数据，热加载；核心界面固定不开放（§18）。

**非目标（v1）**

- 不做商业产品：不做多用户、账号、云同步、权限系统。只支持 macOS。一个 daemon 只管一个工作区（仓库）。
- 不做云端和多人协作（留了接缝，见 §24）。
- 不做第二个 adapter（只按接口写好 Claude Code 一个）。
- 不做设置 UI：一个配置文件。
- 不存任何 API key：复用 Claude Code 自己的登录。
- **daemon 自身崩溃或升级时 agent 进程不保证存活**，靠 Claude Code 的会话恢复兜底（§7.5）。

**开源：** 计划以 Apache-2.0 开源（仓库目前仍是私有）。因此：不提交任何个人路径、令牌或机器特定配置，
配置一律在 `~/.captain/config.json`；依赖只选与 Apache-2.0 兼容的许可证（MIT/BSD/Apache/ISC），CI 里加许可证检查。

**和旧系统原则的偏离：** 旧 Captain 的原则是"无 DB、无 daemon"。这一版两条都破了，这是
有意的：要让 agent 脱离窗口存活，就必须有一个常驻进程持有 pty；有了常驻进程，SQLite 的
并发问题也随之消失（只有它一个 writer）。

## 2. 技术选型

| 层 | 选择 | 理由 / 备注 |
|---|---|---|
| 后台 | `captaind`：Node（固定版本）+ TypeScript | 持有 pty、DB、策略、调度 |
| 外壳 | Electron + TypeScript；**浏览器版**（daemon 本地提供 Web UI，Luke 12/14 定）| Luke 不写 Rust，Tauri 否决；两种外壳共用同一套 React 前端（§9.4） |
| UI | React + Vite + zustand | |
| 终端 | 前端 xterm.js（WebGL renderer）；daemon 端 node-pty + `@xterm/headless` + serialize addon | 输出流**绝不**进 React state |
| 树/图 | React Flow + ELK.js 自动布局 | dagre 备选 |
| 存储 | SQLite（better-sqlite3），WAL | 只在 daemon 里 |
| CLI | `capi`，Node/TypeScript，纯 socket 客户端 | 无原生模块 |
| 协议 | 共享 `protocol` 包，zod schema | daemon、应用、CLI 共用类型 |
| 自启 | launchd（LaunchAgent） | |
| 安装 | `curl … \| sh` 一行安装到用户目录，不用 DMG、不要管理员权限（§7.8） | 公司电脑不能装 DMG |
| 包管理 / 测试 | pnpm workspace；vitest；Playwright（Electron 和浏览器） | |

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

  BR[浏览器版<br/>同一套 React 前端]
  DB[(SQLite<br/>~/.captain/captain.db)]
  LOG[(run 日志<br/>~/.captain/runs/)]
  CLI[capi CLI]
  P1[claude: Captain]
  P2[claude: worker ...]
  Git[(git 快照)]

  EM <-- ~/.captain/captaind.sock --> API
  CLI <-- 同一 socket --> API
  BR <-- http://127.0.0.1 + WebSocket --> API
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
2. **Agent 只通过 `capi` CLI 改状态**（通话里的"CLI 是唯一入口"）。`capi` 是一个薄客户端，把命令发给
   daemon。UI 的编辑（拖拽改父节点、改模型）走同一批命令，事件 `actor` 记为 `user`。
3. **Electron 和浏览器页面都不持有任何状态和进程。** 它们可以随时退出、崩溃、升级，对 agent 零影响。
   两者跑的是同一个 `ui` 包，只是到 daemon 的传输不同（§9.4）。
4. 读也走 daemon：应用通过 RPC 查询、通过订阅拿增量事件，不直接读 DB 文件。简单、一致，
   个人数据量下性能足够。

## 4. 代码结构

代码按两个维度组织：**横向是包**（谁能依赖谁，由进程边界决定），**纵向是领域**（一个功能从协议到界面的所有代码，
在每个包里用同一个名字）。新增功能时，先确定它属于哪个领域，然后在各包的同名目录里加代码，而不是另起炉灶。

### 4.1 包与依赖方向

pnpm workspace，8 个包（Dashboard 自定义 widget 的 SDK 推迟到“以后”，§18.6）。依赖**只能朝一个方向**：

```mermaid
flowchart BT
  protocol[protocol<br/>类型 · schema · 方法表]
  core[core<br/>DB · 命令 · 查询 · 派生]
  adapters[adapters<br/>agent 翻译层]
  daemon[daemon<br/>captaind]
  cli[cli<br/>capi]
  tui[tui<br/>capi tui]
  ui[ui<br/>React 前端]
  desktop[desktop<br/>Electron 外壳]
  core --> protocol
  adapters --> protocol
  daemon --> core & adapters & protocol
  cli --> protocol
  tui --> cli & protocol
  ui --> protocol
  desktop --> ui & protocol
```

| 包 | 职责 | 可以依赖 | 不可以依赖 | 运行在 |
|---|---|---|---|---|
| `protocol` | 所有共享类型、zod schema、方法表、权限矩阵、状态转移表、事件类型、线协议 | 只有 zod | 任何别的包、任何 `node:` 模块 | 所有进程 |
| `core` | SQLite schema 与迁移、命令（唯一写路径）、查询、纯派生计算、渲染（PLAN.md、快照） | protocol、better-sqlite3 | adapters、daemon；任何进程、网络、git、文件监视 | 只在 daemon（和测试）里 |
| `adapters` | 每种 agent 的翻译：命令行、settings、hook/流 → 中性事件、消息投递方式 | protocol | core、daemon、`child_process`、node-pty | 只在 daemon 里 |
| `daemon` | 把以上组装成常驻服务：所有副作用（进程、git、网络、钥匙串、文件监视）都在这里 | core、adapters、protocol、node-pty、@xterm/headless、web-tree-sitter | cli、app | launchd 下的固定版本 Node |
| `cli` | `capi`：方法表 → 命令行；少量不需要 daemon 的本地命令 | protocol | core、daemon、任何原生模块 | 任意 Node（随 daemon 安装） |
| `tui` | `capi tui`：终端里的全屏界面（Home、任务页、嵌入 agent 的真终端），自己画字符网格；单独打包，`capi tui` 时才加载（Luke 12/16 定，docs/proposals/TUI.md） | protocol、cli（socket 客户端）、@xterm/headless | core、daemon、adapters、ui、任何原生模块 | 任意 Node（随 capi 安装） |
| `ui` | 全部界面（React）。只认一个 `Transport` 接口，不知道自己跑在 Electron 还是浏览器里 | protocol、Monaco、React Flow、xterm.js | core、daemon、adapters、`electron`、任何 `node:` 模块 | Electron renderer 或浏览器 |
| `desktop` | Electron 外壳：main 只做 socket 客户端和字节桥，preload 实现 `Transport`，原生对话框和通知 | ui、protocol | core、daemon、adapters | Electron |

一句话：**`core` 管数据但没有副作用，`daemon` 管副作用但不直接写表（写表一律调 `core` 的命令），`adapters` 只翻译。**

### 4.2 领域

| 领域 | 内容 | 正文章节 |
|---|---|---|
| `tasks` | 任务树、依赖、派生状态（ready / wave / 关键路径 / 徽标）、归档与删除 | §5.2、§5.9 |
| `plans` | 计划散文、Approve 物化、评论与锚点 | §5.5、§11 |
| `runs` | run 生命周期、进程、终端、对账、恢复、卡死检测 | §6、§7.3–7.5 |
| `asks` | Needs you、路由（route_to）、决定入 wiki | §5.4 |
| `captain` | Captain / leader 的协调逻辑、对话坞消息、checkpoint | §11 |
| `orchestration` | 调度、限额、verifier、策略规则 | §12、§13 |
| `git` | 集成分支、worktree、task_commits、分支租约、git hooks | §19.3 |
| `sources` | 通用轮询：数据源类型、快照、比较、去重 | §14.1–14.3 |
| `subscriptions` | 订阅匹配、动作、投递、处理人 / 接手 / 升级、合并限速 | §14.4–14.5 |
| `code` | 只读代码阅读、diff（含按任务树）、PR 版本、跳转、搜索 | §19 |
| `dashboard` | 布局、widget、批准流程 | §18 |
| `secrets` | 钥匙串、按主机绑定（sources 和 dashboard 共用） | §18.3 |
| `wiki` / `artifacts` | wiki 页面、产物、通用链接 | §5.6 |
| `system` | daemon 生命周期、配置、升级、版本、事件流 | §7、§9 |

每个领域在各包里的落点（没有的就是该领域在那一层没有代码）：

| 领域 | protocol/methods | core/domains | daemon/domains | app/features |
|---|---|---|---|---|
| tasks | `task.ts` | `tasks/` | — | `home/`、`tree/` |
| plans | `plan.ts`、`comment.ts` | `plans/` | — | `plan-review/` |
| runs | `run.ts` | `runs/` | `runs/` | `task-detail/` |
| asks | `ask.ts` | `asks/` | — | `home/NeedsYou` |
| captain | `captain.ts` | `captain/` | `captain/` | `captain-dock/` |
| orchestration | — | — | `orchestration/` | — |
| git | `git.ts` | `git/` | `git/` | — |
| sources | `source.ts` | `sources/` | `sources/` | — |
| subscriptions | `watch.ts`、`event.ts` | `subscriptions/` | `subscriptions/` | `task-detail/Subscriptions` |
| code | `code.ts` | — | `code/` | `code/` |
| dashboard | `dashboard.ts` | `dashboard/` | `dashboard/` | `dashboard/` |
| secrets | `secret.ts` | — | `secrets/` | — |
| browser | `browser.ts` | `browser/` | `browser/` | `browser/` |
| wiki / artifacts | `wiki.ts`、`artifact.ts` | `wiki/`、`artifacts/` | — | `wiki/`、`home/ArtifactsPanel` |
| system | `daemon.ts`、`events.ts`、`system.ts` | `meta/`、`events/` | `lifecycle/`、`server/` | — |

### 4.3 目录树（到文件级）

```
captain-ide/
  package.json  pnpm-workspace.yaml  tsconfig.base.json
  eslint.config.js                # 自定义规则见 4.5
  .dependency-cruiser.cjs         # 包之间、daemon 领域之间的依赖方向
  scripts/
    build.ts                      # 一次构建全部包，注入同一个 BUILD_HASH（§7.7）
    install-runtime.ts            # 下载固定版本 Node 到 ~/.captain/runtime/
    install.sh                    # curl 一行安装（§7.8）
    release.ts                    # 打 tarball、SHA256SUMS、离线密钥签名
    license-check.ts              # 依赖许可证与 Apache-2.0 兼容

  packages/protocol/src/
    index.ts  version.ts
    ids.ts                        # 带前缀 UUIDv7：newId('task')、kindOf、shortId、idMatches
    enums.ts                      # Role、RunState、TaskIntent、AskKind、Origin、ActionKind …
    transitions.ts                # run 状态转移表（§6.1）
    entities/                     # 每个领域一个文件：zod schema + 推导类型
      task.ts plan.ts run.ts ask.ts captain.ts git.ts source.ts subscription.ts
      dashboard.ts wiki.ts artifact.ts
    events.ts                     # 内部事件类型联合（task.* run.* pr.* item.* …）
    agent-events.ts               # 中性 AgentEvent（§8.1）
    predicates.ts                 # 订阅用的 JSON 谓词 schema（§14.4）
    permissions.ts                # 声明式“角色 × 方法 × 资源范围”表（§10.4）；求值在 daemon
    errors.ts                     # 错误码 ↔ CLI 退出码
    methods/
      define.ts                   # defineMethod()
      index.ts                    # METHODS：唯一方法表
      task.ts plan.ts comment.ts run.ts ask.ts captain.ts git.ts source.ts watch.ts
      code.ts dashboard.ts secret.ts browser.ts wiki.ts artifact.ts events.ts daemon.ts system.ts
    wire/ frames.ts  handshake.ts

  packages/core/src/
    index.ts                      # createCore(db) → { cmd, query }，唯一出口
    db/ open.ts  migrate.ts  backup.ts
        migrations/0001_init.sql  # §5 的全部表；之后每次改表一个文件
    tx.ts                         # command()：同步事务、事件、CAS、幂等、dry-run
    events/ append.ts  read.ts  inverse.ts
    domains/                      # 每个领域：commands.ts（同步写）+ queries.ts（读）+ 纯函数
      tasks/          commands.ts  queries.ts  cleanup.ts  derive/ready.ts  derive/waves.ts  derive/criticalPath.ts
                      derive/badges.ts  derive/displayState.ts
      plans/          commands.ts  queries.ts  anchors.ts  render/planMd.ts
      runs/           commands.ts  queries.ts  verdicts.ts
      asks/           commands.ts  queries.ts
      captain/        commands.ts  queries.ts   # captain_messages
      git/            commands.ts  queries.ts   # 任务分支元数据、task_commits、branch_leases
      sources/        commands.ts  queries.ts   # sources、watch_state
      subscriptions/  commands.ts  queries.ts   # subscriptions、deliveries
      dashboard/      commands.ts  queries.ts
      wiki/           commands.ts  queries.ts  search.ts
      artifacts/      commands.ts  queries.ts  links.ts
      meta/           commands.ts
    render/ snapshot.ts           # 快照导出（跨领域）
  packages/core/test/             # 内存 SQLite

  packages/adapters/src/
    types.ts  registry.ts
    claude-code/
      index.ts  launch.ts  settings.ts  hook-schemas.ts  stream-schemas.ts
      translate.ts  send.ts  screen.ts  statusline.ts
  packages/adapters/test/fixtures/  # 真实 hook / stream 样本，契约测试

  packages/daemon/src/
    main.ts                       # 只做编排：按 §7.2 顺序启动各领域
    config.ts  log.ts  bus.ts     # bus：core 产生的事件在进程内的分发（订阅者：server、subscriptions、orchestration …）
    lifecycle/                    # system 领域
      singleInstance.ts  startup.ts  crashLoop.ts  drain.ts  upgrade.ts  launchd.ts
    server/                       # 进来的请求
      socketServer.ts  connection.ts  identity.ts  dispatch.ts
      handlers.ts                 # 方法名 → 领域 service 函数的注册表（§4.6）
      permissions.ts              # 求值 protocol 的权限表，用 core 查询判断资源归属
      eventStream.ts              # 客户端事件订阅、sinceSeq 补发
      web/                        # 浏览器版（§9.4）：只监听 127.0.0.1
        httpServer.ts             # 静态文件（ui 的构建产物）、/auth 一次性登录
        wsGateway.ts              # WebSocket ↔ 同一套 dispatch 和终端流
        guards.ts                 # Host / Origin 校验、cookie 会话、CSP 头
      terminalStream.ts           # 终端连接：快照 + 实时字节、背压丢帧
    domains/
      runs/
        service.ts                # 用例：startRun / sendToRun / stopRun（§4.6），所有入口共用
        supervisor.ts             # spawn / send / stop / attach 的唯一入口
        ptyProcess.ts  pipeProcess.ts  procTree.ts
        screen.ts                 # @xterm/headless + serialize，维护 parsedSeq
        logWriter.ts  keyframes.ts
        reconciler.ts  resume.ts  spool.ts  reaper.ts
      captain/  service.ts  chat.ts  checkpoint.ts  leader.ts
      orchestration/  service.ts  scheduler.ts  limits.ts  verifier.ts
                      policies.ts  onStop.ts  onPermission.ts
      git/
        git.ts                    # 调系统 git 的薄封装（唯一允许 spawn git 的地方）
        gh.ts                     # 调 gh 的薄封装
        branches.ts               # 集成分支、base_sha（§19.3）
        worktrees.ts              # 每个 run 的 worktree 创建与清理
        commits.ts                # 扫描 base..HEAD → task_commits
        lease.ts                  # 分支租约
        hooks/ pre-push.sh  prepare-commit-msg.sh   # 装进 worktree 的 git hooks
      sources/
        registry.ts  scheduler.ts  snapshot.ts      # 通用层
        kinds/ githubPr.ts  httpJson.ts  command.ts   # 快照型 SourceKind（§14.2）
        presets/ prometheus.json                    # http-json 之上的预设
        streams/ logTail.ts                         # 流式 StreamSource，只给 Dashboard
      subscriptions/
        match.ts                  # 谓词求值（纯函数）
        actions.ts                # set_task / ask_user / notify / wake_run / wake_leader / spawn_run / notify_captain
        delivery.ts               # handler 选择、claim、超时升级（§14.4）
        coalesce.ts               # 合并窗口、限速、风暴保护
      code/
        read.ts  search.ts        # 文件树、读文件、ripgrep
        diff.ts                   # 普通 diff
        taskDiff.ts               # 按任务树的 diff：子任务 / 父任务整体 / 按子任务筛选（§19.3）
        prRevisions.ts            # 监听 bus 上的 pr.* 事件，保存 PR 版本 ref；版本对比
        symbols/treesitter.ts
      dashboard/  loader.ts  approvals.ts
      secrets/    keychain.ts  binding.ts           # 按主机绑定替换
      browser/    service.ts  chrome.ts  sessions.ts  screencast.ts  snapshot.ts  guards.ts   # 内嵌浏览器（§20）
    workers/  snapshot.worker.ts  symbols.worker.ts   # 每日 DB 备份不需要 worker 线程：在线 backup 本身分步，放在 lifecycle/backup.ts

  packages/cli/src/
    main.ts  build-commands.ts  annotations.ts  args.ts  output.ts  client.ts
    local/ daemon.ts  hook.ts  statusline.ts         # 不需要 daemon 的命令
  packages/cli/bin/capi

  packages/ui/src/                # 全部界面，Electron 和浏览器共用
    main.tsx  App.tsx  routes.tsx
    transport/ types.ts           # Transport：call / subscribe / openTerminal / confirm
               ws.ts              # 浏览器：WebSocket 到 daemon
    api/       rpc.ts  useQuery.ts  useEvents.ts  useMutation.ts   # 只经 Transport
    store/     ui.ts  cache.ts       # 只存视图状态和查询缓存
    shared/    terminal/XtermView.tsx  monaco/setup.ts  monaco/shiki.ts  ui/  links.ts（path:line@sha 识别）
    features/
      home/          TaskList  ParentRow  Badges  CaptainStatus  NeedsYou  ArtifactsPanel
      tree/          TreeView  elkLayout  nodes/  edges/
      task-detail/   TaskDetail  RunsTable  TerminalPane  ReplayScrubber  VerdictBadge  Subscriptions  ChangesTab
      plan-review/   PlanTree  PlanProse  CommentThreads  NodeContextMenu
      captain-dock/  ChatView  TurnGroup  SlashInput  RawEventsView
      code/          CodeView  DiffView  TaskDiffView  FileTree  QuickOpen  providers
      wiki/          WikiList  WikiPage  SupersededBanner
      dashboard/     Grid  widgets/
      browser/       BrowserPane  TabStrip  TakeOverBar
  packages/desktop/src/           # Electron 外壳，很薄
    main/      index.ts  daemonClient.ts  terminalBridge.ts  kickstart.ts  confirm.ts（原生确认框）
    preload/   index.ts           # 实现 ui 的 Transport（IPC + MessagePort）
    electron-builder.yml

  e2e/                            # Playwright（Electron 和浏览器两种外壳跑同一批用例）
  docs/  design/
```

### 4.4 daemon 内部的依赖规则

daemon 是最大的包，内部也要有方向，否则很快变成一团：

```
server ──→ 所有 domains（只通过各领域导出的 service 接口）
lifecycle ──→ 所有 domains（只调 start / stop）

subscriptions ──→ runs、git、captain          （投递、租约、通知 Captain）
orchestration ──→ runs、git                    （派发、worktree）
captain ──────→ runs
code ─────────→ git
dashboard ────→ sources、secrets
sources ──────→ secrets、git（github-pr 用 gh）
runs ─────────→ adapters（包）
git、secrets ─→ 无（叶子）
```

- 领域之间**只通过 service 接口**调用（每个领域的 `service.ts`，由 `index.ts` 导出），不 import 对方的内部文件。
  一个用例只有一个实现：比如“启动一个 run”只有 `runs.startRun`，dispatch、scheduler、订阅动作（`spawn_run`）、
  对账恢复、checkpoint 都调它，不各自拼“建记录 → 建 worktree → adapter.plan → supervisor.start”。
- code 领域不被 sources 调用：PR 版本 ref 由 `code/prRevisions.ts` 监听 bus 上的 `pr.*` 事件自己保存。
- 反方向的通知（比如 runs 里一个 run 结束了，orchestration 要知道）**走 `bus.ts` 的事件**，不直接调用，避免循环依赖。
- `git.ts`、`gh.ts` 是唯一允许 spawn `git` / `gh` 的地方；`keychain.ts` 是唯一碰钥匙串的地方；`supervisor.ts` 是唯一碰 agent 进程的地方。
- 这些规则写进 `.dependency-cruiser.cjs`，CI 检查。

### 4.5 机械检查

- dependency-cruiser：4.1 的包方向、4.4 的 daemon 领域方向、`protocol` 不 import `node:` 模块、原生模块只出现在 core / daemon。
- ESLint 自定义规则：
  - `core/src/domains/**/commands.ts` 里禁止 `await`（同步事务，§5）；
  - `ui/**` 禁止 `electron`、`ipcRenderer` 和 `node:` 模块，只能经 `Transport`；
  - `adapters/**` 禁止 `child_process`、node-pty；
  - `daemon/src/domains/**` 里除 `git/git.ts`、`git/gh.ts` 外禁止 spawn `git` / `gh`。
- 方法表完整性测试：每个方法都有权限、CLI 注解、示例（§10.1）。
- Playwright：每个 UI 动作恰好调用一个方法。

### 4.6 关键接口

**方法定义**（`protocol/methods/define.ts`）。方法表是 daemon 分发、权限检查、CLI 生成、renderer 调用的共同来源：

```ts
export interface MethodDef<P extends z.ZodTypeAny, R extends z.ZodTypeAny> {
  name: `${Noun}.${string}`;          // 'task.update'
  params: P; result: R;
  mutates: boolean;                   // true → 支持 dryRun、idempotencyKey、写事件
  perm: PermRule;                     // 声明式：允许的角色和资源范围（own_task / subtree / any），§10.4
  cli: { verb: string; positional?: (keyof z.infer<P>)[]; fileArgs?: string[];
         aliases?: Record<string, string>; examples: string[] };
}
```

protocol 不知道哪个领域处理哪个方法（原来的 `domain` 字段删掉了，它把 daemon 的内部结构漏进了共享包）。
daemon 的 `server/handlers.ts` 按方法名注册处理函数，单元测试检查 `METHODS` 的每一项恰好有一个 handler、没有多余的。

**命令包装**（`core/tx.ts`）。所有写都经过它，保证"一次事务 = 状态表更新 + 事件 + 幂等记录"：

```ts
export interface Ctx { actor: Actor; now: string; dryRun: boolean; idempotencyKey?: string }
export type Command<P, R> = (db: Db, ctx: Ctx, params: P, emit: (e: EventInput) => void) => R;
export function command<P, R>(name: string, fn: Command<P, R>):
  (db: Db, ctx: Ctx, params: P) => { result: R; events: Event[] };
// 幂等命中 → 返回记录的结果；否则 db.transaction(() => { fn；追加事件；写幂等记录 })()；
// dryRun → 执行后回滚，返回本应产生的事件
```

**领域 service（用例层）**（daemon 每个领域的 `service.ts`）。一个用例一个函数，组合 core 命令和副作用；
所有入口调同一个函数：

```ts
// daemon/domains/runs/service.ts
export interface RunsService {
  startRun(req: { taskId: TaskId; role: Role; brief?: string; resume?: SessionRef }, actor: Actor): Promise<RunId>;
  sendToRun(runId: RunId, text: string, origin: Origin): Promise<SendResult>;
  stopRun(runId: RunId, opts?: { force?: boolean }): Promise<void>;
}
// startRun：core.cmd.runs.create → git.worktrees.ensure → adapter.plan → supervisor.start → core.cmd.runs.started
```

每个领域的 `index.ts` 另外导出生命周期 `{ start(ctx), stop(reason: 'drain' | 'shutdown') }`，lifecycle 只认这个。

**Supervisor**（`daemon/domains/runs/supervisor.ts`）。daemon 里唯一碰 agent 进程的地方：

```ts
export interface Supervisor {
  start(runId: RunId, plan: LaunchPlan): Promise<void>;
  send(runId: RunId, text: string, opts?: { interrupt?: boolean }): Promise<SendResult>;
  stop(runId: RunId, opts?: { force?: boolean }): Promise<void>;
  attach(runId: RunId, sink: TerminalSink): { snapshot: Snapshot; detach(): void };
  screen(runId: RunId, lines?: number): string;
  active(): RunId[];
}
```

**数据源与投递**：`SourceKind` 见 §14.2；投递记录：

```ts
export interface Delivery {
  id: DeliveryId; eventSeq: number; subscriptionId: SubscriptionId;
  target: RunId; role: 'handler' | 'fyi';
  state: 'queued' | 'delivered' | 'claimed_away' | 'escalated' | 'done';
  escalateAt?: string;                           // 处理人超时升级给 leader（§14.4）
}
```

**dispatch 流程**（`daemon/server/dispatch.ts`）：

```
帧解码 → identity（token → actor）→ METHODS[name] 校验 params → permissions.evaluate(actor, METHODS[name].perm, 资源)
  → handlers[name]（领域 service 的函数）→ 结果按 result schema 校验 → 回包
  → 期间 core 产生的事件经 bus 分发给 eventStream（客户端）和其他领域（subscriptions、orchestration …）
```

### 4.7 三个进程各自怎么组织

- **daemon**：`main.ts` 只做编排。`server/` 接请求，按方法表交给 `domains/*`；领域通过 `core` 写数据、通过自己的副作用模块
  （supervisor、git、keychain、HTTP）碰外部世界；领域之间的反向通知走 `bus`。重活放 `workers/`，保证事件循环不被阻塞（R1）。
- **界面（ui + 两种外壳）**：Electron 的 `main/` 不持有业务状态，只有一条到 daemon 的控制连接和每个终端的字节桥；浏览器版直接用
  WebSocket 连 daemon。`ui/features/` 和领域对应，
  每个 feature 只通过 `api/` 的 hooks 读写；`shared/` 放终端、Monaco 等重组件。真正的状态永远以 daemon 为准。
- **CLI**：`main.ts` 是通用解释器，根据方法表和注解把参数翻译成请求，几乎没有按命令写的代码；只有 `local/` 里几个必须在
  daemon 不在时工作的命令是手写的。打包成单文件，随 daemon 安装，版本一致（§7.7）。

### 4.8 测试的代码位置

完整策略见 §17（单元测试 + 黑盒测试两层）。

```
packages/*/test/            # 单元测试，和被测包放在一起（protocol、core、adapters、daemon 的纯函数）
test/blackbox/              # 黑盒测试：只依赖 protocol 和测试工具，不 import 任何内部模块
  harness.ts                # 起隔离的世界：临时 CAPTAIN_HOME、真 daemon、假 agent、假 GitHub、临时 git、测试时钟
  fake-github/              # 回放 GraphQL / REST 的本地服务 + 假 gh
  cases/                    # 按领域：runs/ reconcile/ cli/ subscriptions/ sources/ git/ captain/
  chaos/                    # 随机 kill -9 的变体
  ui/                       # Playwright 关键流程（Electron 和浏览器各跑一遍）
test/fake-agent/            # 按 YAML 剧本扮演 Claude Code
test/contract/              # 真实 Claude Code 的契约测试与 fixture 录制
```

### 4.9 构建与安装产物

- `scripts/build.ts` 一次产出三样东西，带同一个 `BUILD_HASH`：
  - `dist/daemon/`：esbuild 打包的 daemon + CLI 单文件 + 原生模块（针对固定 Node 版本编译）+ tree-sitter 的 WASM 语法文件。
    安装到 `~/.captain/daemon/<hash>/`，`~/.captain/daemon/current` 指向它（升级时原子切换，§7.6）。
  - `dist/ui/`：Vite 构建的静态前端（含 Monaco、Shiki 资源）。daemon 用它提供浏览器版，Electron 也加载它。
  - `dist/desktop/`：electron-builder 产出的 `.app`（`dir` 目标，不打 DMG），不含任何原生模块。
  - 发布时 `scripts/release.ts` 把以上打成每个架构一个 tarball（§7.8）。
  - `capi` 的 shim：`~/.local/bin/capi` → `~/.captain/daemon/current/bin/capi`。
- 开发模式：`pnpm dev` 起一个用开发目录（`~/.captain-dev/`）的 daemon 和带热更新的 Electron，不碰正在日常使用的那套。
  用 Captain 开发 Captain 时，开发版崩了不能把日用版的 agent 带走。

### 4.10 Linter 与代码风格

适用于 Captain 自己的仓库。人写的代码和 agent 写的代码同样受约束，规则都是机械检查，不靠自觉。

**工具选型**

| 用途 | 选择 | 理由 |
|---|---|---|
| 类型检查 | TypeScript 6.0（typescript-eslint 还不支持 7.0）`strict`，另开 `noUncheckedIndexedAccess`、`exactOptionalPropertyTypes`、`noImplicitOverride`、`verbatimModuleSyntax` | 最便宜的一层检查，越严越好 |
| Lint | ESLint（flat config）+ typescript-eslint `strictTypeChecked` 和 `stylisticTypeChecked`；React 加 `eslint-plugin-react`、`react-hooks` | 需要类型感知的规则和自定义规则（见下），这两点 Biome 目前做不到 |
| 格式化 | Prettier：`printWidth: 100`、单引号、尾逗号 `all`、有分号 | 不争论格式；lint 不管格式，格式只归 Prettier |
| 依赖方向 | dependency-cruiser（4.5） | |
| 提交信息 | Conventional Commits（`feat:`、`fix:`、`refactor:` …），commitlint 检查 | 开源后生成 changelog |
| git hooks | lefthook | 快，配置在仓库里，worktree 里同样生效 |

**重点规则**（全部 error，不用 warn，warn 等于没有）

- 异步：`no-floating-promises`、`no-misused-promises`、`await-thenable`。daemon 里漏掉的 promise 就是吞掉的错误。
- 类型：禁止 `any`（外部数据一律 `unknown` + zod 解析）；禁止非空断言 `!`；`switch-exhaustiveness-check`（状态机、事件类型的 switch 必须穷尽）；`consistent-type-imports`。
- 模块：禁止 default export，只用具名导出；只在包和领域的 `index.ts` 做汇总导出；import 顺序固定（node 内置 → 外部 → workspace 包 → 相对路径）。
- 杂项：`eqeqeq`、`prefer-const`、禁止 `console`（用 `log.ts` 的结构化日志）。
- React：`rules-of-hooks`、`exhaustive-deps`；组件里禁止直接用 `fetch` / `ipcRenderer`。

**自定义规则**（对应 4.5 的机械检查）。目前用 `eslint.config.js` 里按路径配置的 `no-restricted-imports` / `no-restricted-syntax`
实现，够用就不建本地插件；`sql-only-in-core`、`external-text-fenced` 等到有代码可查时再加（必要时那时再建 `tools/eslint-plugin-captain/`）。

| 规则 | 检查什么 |
|---|---|
| `no-await-in-command` | `core/**/commands.ts` 里禁止 `await`（同步事务） |
| `ui-shell-agnostic` | `ui` 里禁止 import `electron`、`node:` 模块，保证两种外壳都能跑 |
| `adapters-no-process` | adapters 里禁止 `child_process`、node-pty |
| `git-only-via-module` | daemon 里只有 `git/git.ts`、`git/gh.ts` 能 spawn `git` / `gh` |
| `sql-only-in-core` | SQL 字符串只能出现在 `core` |
| `external-text-fenced` | 投递给 agent 的消息模板里，外部文本字段必须经过 `fence()`（§10.5、§14.6） |

**命名约定**

| 对象 | 约定 | 例 |
|---|---|---|
| 模块文件 | camelCase | `supervisor.ts`、`taskDiff.ts` |
| React 组件文件 | PascalCase | `TaskDetail.tsx` |
| 类型、接口 | PascalCase，不加 `I` 前缀 | `RunState`、`Supervisor` |
| zod schema | `XxxSchema`，类型用 `z.infer` 推导 | `TaskSchema` → `type Task` |
| 函数 | camelCase，动词开头 | `startRun`、`computeWaves` |
| 常量 | 只有真正的常量用 UPPER_SNAKE | `PROTOCOL_VERSION` |
| 方法名 | `名词.动词`，camelCase | `task.update`、`event.claim` |
| 事件类型 | `名词.过去式或状态`，snake_case | `task.created`、`pr.ci_failed` |
| 数据库表和列 | snake_case，表名复数 | `task_commits.run_id` |
| id | 类型前缀 + UUIDv7（32 位十六进制，无连字符） | `t_0193…` |
| CLI 选项 | kebab-case | `--expect-version` |

**其他约定**
- 错误：抛带错误码的 `CaptainError(code, message, hint)`，错误码在 `protocol/errors.ts` 统一定义，直接映射 CLI 退出码。
- 时间：内部一律 UTC ISO 字符串；只在 UI 渲染时转本地时区。
- 优先函数，不用类；只有持有生命周期状态的东西（Supervisor、各领域 service）才用类或闭包对象。
- 代码、标识符、注释、提交信息用英文（项目要开源）；界面文案集中在 `renderer/shared/strings.ts`，以后可以做多语言。
- 注释只写"为什么"，不复述代码在做什么。

**怎么强制**

| 时机 | 跑什么 |
|---|---|
| pre-commit（lefthook） | 对暂存文件跑 Prettier（自动修）和 ESLint；commitlint |
| pre-push（lefthook） | 全量类型检查、dependency-cruiser、单元测试 |
| CI（必须通过才能合并） | 全量 Prettier 检查、ESLint、类型检查、dependency-cruiser、许可证检查、单元 + 黑盒测试 |

**agent 写的代码**
- agent 的 worktree 是同一个仓库，lefthook 的 hooks 同样生效。
- Bash 权限规则里拒绝 `git commit --no-verify` 和 `git push --no-verify`（§11 的允许规则同一套机制）；即使绕过，CI 也会拦住。
  实现（Luke 12/16 定：commit 和 push 不用他批，`daemon/src/domains/runs/policy.ts`）：worker 不问就能 `git add`、`git commit`、
  `git push [-u|--set-upstream] origin captain/<自己的任务>`（只这几种写法，不带通配）；push 别的分支、`--force`、删远端分支、`git -c …` 照旧要批；
  `--no-verify` / `-n` 直接拒绝。
- **验收门槛**：`capi task verify` 先跑工作区配置的检查命令（对这个仓库就是 `pnpm lint && pnpm typecheck && pnpm test:unit`），
  不通过就不会进入 verifier，任务也不能 `done`。这是策略层的一条规则（§12），不是给 agent 的建议。
- 仓库根目录放 `CLAUDE.md` 和 `CONTRIBUTING.md`，写明上面这些约定，worker 的角色提示指向它们。

**Captain 管理的其他仓库**：上面这些是 Captain 仓库自己的规则。Captain 管别的仓库时，用那个仓库自己的 lint 和测试命令，
配置在工作区的 `verify.commands` 里（§15），验收门槛的机制相同。


## 5. 数据模型

数据库：`~/.captain/captain.db`。WAL 模式。better-sqlite3 是同步 API，所以**每个命令是一个同步的
`db.transaction()` 函数，内部不允许 `await`**（lint 规则强制）。这样"读 → await → 写"的竞态根本写不出来；
需要外部 IO 的命令拆成"先做 IO，再进一个同步事务"。

**id**：全部是带类型前缀的 UUIDv7（`t_0193…`、`r_0193…`），全局唯一，以后搬到云端或合并多台机器不冲突；
输出时默认显示**最后 8 位**（`t_` + 随机部分）；CLI 和 UI 接受唯一前缀或唯一尾部（≥4 位）。不用前 8 位：UUIDv7 开头是毫秒时间戳，
同一分钟建的任务前 8 位完全相同（Luke 12/14 同意，见 protocol `ids.ts`）。

### 5.1 事件日志（追加写；唯一的例外是删除任务，§5.9）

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

CREATE TABLE idempotency (               -- 与 cmd_id 分开：no-op 命令也要能记住结果
  actor TEXT NOT NULL, key TEXT NOT NULL, method TEXT NOT NULL,
  params_hash TEXT NOT NULL, result TEXT NOT NULL, ts TEXT NOT NULL,
  PRIMARY KEY (actor, key)               -- 同 key 不同参数 → 报错；保留 7 天
);
CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);  -- daemon_epoch、崩溃计数、last_checkpoint_at、schema 版本
```

**取舍：不做纯事件溯源。** 当前状态表和事件在同一事务里写，读永远读状态表。事件用于：
历史、审计，以及给客户端推增量（客户端记住自己看到的最后 `seq`，重连时从那里续）。update 事件存
`{before, after}`，所以以后的回滚 = 生成反向事件、回放（`capi events replay`）= 从空库重建状态表。
**回滚和回放的工具放到 M6**，v1 只保证事件里有足够信息。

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
  phase       TEXT NOT NULL,             -- 'draft'（计划中）| 'approved'
  archived_at TEXT,                      -- 非空 = 已归档（§5.9），和 phase 无关
  intent      TEXT NOT NULL,             -- 只存人/agent 写的意图：'todo'|'blocked'|'verify'|'done'|'cancelled'
  model       TEXT,                      -- 默认模型，run 可覆盖
  effort      TEXT,
  size        TEXT,                      -- 'S'|'M'|'L'，计划期信息
  kind        TEXT,                      -- 可选任务类型（bugfix/feature/refactor/ui…），给模型实验和 eval 分组（§21、§24.1）
  leader_run_id TEXT,                    -- 父任务的 leader run（见 §11）
  picked_run_id TEXT,                    -- 多次运行时选中作为结果的那个（任务详情的 ★）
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

```sql
CREATE TABLE plans (                     -- 每个顶层任务一份计划的"散文部分"
  root_task_id TEXT PRIMARY KEY REFERENCES tasks(id),
  prose        TEXT NOT NULL DEFAULT '', -- TL;DR、Contract、Done when 等手写部分（markdown）
  version      INTEGER NOT NULL DEFAULT 1,  -- 计划评审页的 v2
  approved_at  TEXT, approved_by TEXT
);
```

- **CAS**：改任务的命令带 `expectVersion`。**agent 调用时必须显式传**（读到什么 version 就传什么），
  CLI 不替它"先读后写"，否则 CAS 形同虚设。冲突时退出码 4，并返回当前值。每次读都返回 `version`，
  每次写返回新 `version`。
- **计划和执行是同一棵树。** 计划期节点 `phase='draft'`，"Approve" 把子树改成 `approved`，即"物化成
  任务卡"。PLAN.md = `plans.prose` + 从树生成的任务部分。
- **显示状态全部派生，不存**：`ready`（approved、blocker 全 done、是叶子）、`running`/`failed`（看
  当前 run）、`wave`（按依赖分层）、关键路径（依赖图上按 size 权重 S/M/L = 1/2/3 的最长路径）、
  子树徽标。
  实现（#98）：批次从 0 开始；任务不早于父任务开始（父任务的 blocker 挡住整棵子树），不早于每个 blocker 结束，父任务在最后一个子任务结束时结束。
  关键路径用剩余工作量算：done 的任务权重 0，没填 size 按 M；每棵顶层树各一条。归档和 cancelled 的任务不参与。
  任务和自己祖先之间的依赖会和树边组成环，环上和等它的任务没有批次。core 在相关事件后重算，缓存在内存，经 `task.tree` 返回（扁平的节点列表 + 依赖边，不是嵌套树）。没人能写它们，也就不会和 runs 不一致。

### 5.3 运行（run）

```sql
CREATE TABLE runs (
  id            TEXT PRIMARY KEY,
  task_id       TEXT REFERENCES tasks(id),  -- Captain 的 run 为 NULL；leader 指向它负责的父任务
  role          TEXT NOT NULL,              -- 'captain' | 'leader' | 'worker' | 'verifier'
  adapter       TEXT NOT NULL,              -- 'claude-code'
  model         TEXT NOT NULL,
  effort        TEXT,
  cwd           TEXT NOT NULL,
  session_ref   TEXT,                       -- adapter 的会话 id（Claude: --session-id 的 UUID）
  resumed_from  TEXT REFERENCES runs(id),   -- 由会话恢复产生的 run 指向前一个
  pid           INTEGER,
  pgid          INTEGER,
  sid           INTEGER,                    -- 会话 id，杀进程树时用
  pid_start     TEXT,                       -- 进程启动时间，防 pid 复用误杀
  daemon_epoch  INTEGER,                    -- 哪一次 daemon 启动 spawn 的
  state         TEXT NOT NULL,              -- 见 §6.1
  confidence    TEXT NOT NULL,              -- 'certain' | 'guessed'
  taken_over    INTEGER NOT NULL DEFAULT 0,
  run_token     TEXT NOT NULL,              -- 随机令牌，注入 env，CLI 身份校验用（§10.4）
  last_signal   TEXT,                       -- 最近一次 hook 信号
  last_output   TEXT,                       -- 最近一次 pty 输出
  log_path      TEXT NOT NULL,              -- pty 原始输出文件
  tokens_in     INTEGER DEFAULT 0,
  tokens_out    INTEGER DEFAULT 0,
  cost_usd      REAL,                       -- 见 §8.3
  ctx_tokens    INTEGER, ctx_window INTEGER, ctx_pct REAL, -- 上下文占用；ctx_pct 是 agent 自报的百分比，口径可能相对自动压缩阈值（spike §6）
  diff_stat     TEXT,                       -- 运行结束时 git diff --stat 摘要（多次运行对比用）
  exit_code     INTEGER,
  started_at    TEXT, ended_at TEXT
);
```

- pty 原始字节**不进 DB**，写到 `~/.captain/runs/<run_id>.log`（带时间戳分块）。
  已结束 run 的"只读回放"就是把这个文件喂给一个只读 xterm。为了让回放进度条能快速拖动，
  运行期间每 5 分钟把 headless 终端序列化一次存为关键帧（`<run_id>.kf/`），拖动时从最近的关键帧开始重放。
  实现（协议 1.11.0）：日志实际在 `runs/<id>/output.log`，关键帧在旁边的 `runs/<id>/output.kf/`：每帧一个
  `<offset>.ans`（序列化的屏幕），外加 `index.jsonl`（`offset cols rows takenAt`，文件写好后才追加一行）。
  `offset` 是**日志字节偏移**：Screen 的 seq 按 UTF-16 计，日志是 UTF-8，所以 Screen 每次 write 记下这块的
  UTF-8 字节数，xterm 解析完一整块才前进，两边始终对齐在块边界上；日志是追加打开的，起点是启动时的文件大小。
  解析器停在转义序列中间时不取帧（序列化带不走半个序列）。间隔 `CAPTAIN_KEYFRAME_EVERY_MIN`（默认 5，可写小数，
  `off` 关；没设时用 config.json 的 `terminal.keyframeEveryMin`，0 关，改了要重启 daemon），上一帧之后没有新输出就不取，run 结束时再取最后一帧；
  写失败只记日志。`run.keyframes {id}` 列出各帧，`run.keyframe {id, at}` 给 `at` 之前最近的一帧（含 data），
  没有就是 null。回放（ReplayView）有关键帧时：终端改成帧的 cols/rows，写帧，再用 `run.log` 补帧之后到目标位置的字节，
  不再受 16 MiB 限制；没有关键帧的 run 照旧。删除任务时关键帧和日志一起删（cleanup 的 `removalTarget`）。
- 重跑 = 同一 `task_id` 新建一行 run，模型/effort 可以不同。成组的对比实验见 §21。
- `daemon_epoch`：daemon 每次启动在 `meta` 表里自增。对账时用它区分"本次启动的进程"和"上次留下的"。

```sql
CREATE TABLE verdicts (                  -- verifier 的结论（任务详情的 PASS / PARTIAL 10/12）
  id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id),   -- 被验的 run
  verifier_run_id TEXT REFERENCES runs(id),
  result TEXT NOT NULL,                  -- 'pass' | 'partial' | 'fail'
  passed INTEGER, total INTEGER, evidence_ref TEXT, created_at TEXT NOT NULL
);
```

### 5.4 Needs you（收件箱）

```sql
CREATE TABLE asks (
  id         TEXT PRIMARY KEY,
  task_id    TEXT REFERENCES tasks(id),
  run_id     TEXT REFERENCES runs(id),
  kind       TEXT NOT NULL,     -- 'question' | 'verify_fail' | 'stuck' | 'plan_review' | 'permission' | 'interrupted'
  route_to   TEXT NOT NULL,     -- 'user' | 'captain' | 'leader:<run_id>'：谁来回答
  author     TEXT NOT NULL,     -- 提问的 actor，UI 和 CLI 都显示来源
  body       TEXT NOT NULL,
  answer     TEXT,
  state      TEXT NOT NULL,     -- 'open' | 'answered' | 'dismissed'
  created_at TEXT NOT NULL, answered_at TEXT
);
```

首页父任务的徽标（`2 asks you`、`1 FAIL`）= 对子树聚合 `asks.state='open' AND route_to='user'`，递归 CTE。
worker 的问题默认先给该父任务的 leader（设计稿里的"Answer goes to the task's leader"），leader 答不了再升级给用户。
实现（#25）：worker / verifier 不指定 `routeTo` 时，daemon 向上找最近一个有活 leader run 的祖先任务，找到就 `leader:<run>`，
否则 `user`。被路由到的 agent（leader 或 Captain）立刻收到一条消息，用 `capi ask answer` 回答或 `capi ask route --route-to user`
升级（`routed_to_me` 权限：只有被路由到的那一方能答、能转）。回答以消息送回提问的 run。leader run 结束时，路由给它的
未答 ask 自动转给用户。permission ask 只能由用户 `ask.decide`。用户把它转给 leader 时，leader 的回答只是建议：附在卡片下面，卡片仍未决，转回给用户。
写明 `leader:<run>` 时，只认这个问题所在任务或其祖先任务上还活着的 leader（人和 Captain 可以指任何活着的 leader）；别的一律改给人。
回答 `question` 时自动生成一条 wiki 决定记录（§5.6）。
`plan_review`（12/17，M4 评审之前的最小版）：daemon 的 `PlanReviews`（domains/plans/reviews.ts）给“等批”的树开一条
`plan_review` ask（给用户），一棵树只有一条。“等批”的树 = 活的顶层树里有活的草稿节点（草稿根，或 Captain 把已批准任务拆成的草稿子任务，#120），
且根上没有活的 leader（leader 下面的草稿由 leader 自己批）。**什么时候开**：Captain 建完/改完树后跑 `capi plan submit <根> --note "…"`
（协议 1.12.0，`plan.submit`，备注显示在卡片上）；不再按“树停 3 秒”自动开（Mac mini 12/17 发现会开出半成品，Luke 定：Captain 说好了才开）。
兜底：每次 Captain 回合结束，给“没有开着的 review，且最近一次关闭早于子树最后一次改动”的等批树开一条（作者 system）。
草稿都批完 → answered `approved`；取消或归档 → dismissed。**回答它就是打回**：备注以用户消息发给 Captain（Captain 没在跑就由这条消息启动），
树保持草稿，Captain 改完再 submit。TUI：草稿树任一节点的卡片上 `y` 批准（`plan.approve`，用根的版本做 CAS）、`n` 写备注打回；没有卡片的草稿树（人自己 `^b c` 建的）`y` 按两次批准；
卡片列出批准会被拒的叶子（缺 brief / 完成条件）、没选的拆分方案、Captain 的备注。

### 5.5 评论（计划评审）

DECISIONS.md 写的是 `PLAN.comments.json` 侧车文件。既然现在有 SQLite，**评论存在 DB 里，
导出快照时写出 `PLAN.comments.json`**，格式保持原设计。

一个关键改动：**锚点挂在树节点的字段上，不挂在 PLAN.md 的文本偏移上。** PLAN.md 是从树生成的，
每次重新生成文本都会变，按文件偏移锚定一定会漂。锚点 = `(task_id, field, quote, prefix, suffix)`，
渲染时在该字段内模糊匹配；匹配不到就标为"孤儿评论"显示在节点侧边，不静默丢弃。

```sql
CREATE TABLE comment_threads (
  id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
  field TEXT NOT NULL,            -- 'title' | 'brief' | 'acceptance' | 'plan_prose'（plan_prose 时 task_id 是根任务）
  route_to TEXT,                  -- 回复给谁（设计稿：回复给 owner/leader 而不是 Captain）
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

**实现（M4，#160 / #161，协议 1.14.0）**，和上面草稿不同的几处：

- `plans(task_id, prose, version)`：每个任务一份散文（通常是顶层任务），CAS 从 0 开始。`plan.get`（`capi plan show`）
  每次现生成 PLAN.md = 根任务标题/brief/完成条件 + `## Plan` 散文 + `## Tasks`（从树生成：size/模型/effort/批次/关键路径/依赖，
  不含运行状态），并返回 `sections`（每个字段文字在文档里的起始行列），TUI 选中文字靠它映射回 (task, field)。不写进仓库。
- `comment_threads` **不设指向 tasks 的外键**，多存一列 `root_id`：任务删了线程还在、显示为 orphaned。`field` 多一个 `node`
  （整个节点的评论，无引用）；多一列 `label`（plan.check 的意见类别）。DB 只存 `open | resolved`，`orphaned` 是读的时候算的：
  引用文字在字段里找不到（先精确匹配、按 prefix/suffix 挑重复项，再忽略空白差异），或任务已删除/归档。文字改回来就又是 open。
- 评论事件的 entity 是所在任务（订阅 `task` 就能收到，payload 带 threadId）；删任务时清事件会跳过 `comment.*`，所以评论历史留着，replay 结果一致。
- 不存 `route_to`，送给谁按当时的状态算：人的新评论/回复（只有 actor = user 的）草稿阶段送 Captain，已批准的送该任务活着的
  worker，否则最近的 leader，否则 Captain；8 秒内的几条合成一条消息，以人的身份送达（#148）。agent 和 plan.check 的评论不送。
  打回计划时附上未解决的评论；已批准任务的 `task.brief` 带「Open comments」一节，agent 开工就能看到。

**分块的计划（Luke 12/22，协议 1.44.0，迁移 0023，只有 Rust）**：负责人用 `plan.setParts`（`capi plan write`）交
`parts` = 目标、事实、决定（理由、另一个选项、代码片段）、风险（后果、对策）、其他说明，存在 `plans.parts`（JSON）。

- `prose` 由 `parts` 逐字生成并一起存下，所以 PLAN.md、评论定位（`field = plan_prose`）和只认散文的客户端都不用改。
- `plan.setProse` 会清掉 `parts`：旧计划、手写的计划没有 `parts`，界面照旧显示散文。
- 要人回答的问题仍然是 ask，任务仍然在树里；任务的代码片段写在它的 brief 里（代码块），worker 也看得到。

**代码 diff 上的评论（Luke 12/22，协议 1.42.0，迁移 0022，只有 Rust）**：同一套线程，`field = code`，多一个 `code`
= `{path, side, line, endLine}`（评论时那份 diff 里的行号），`quote` 存那几行原文。

- 用 `comment.review` 一次写一条或几条：全部写入或全部不写，合成**一条**消息发给做这个任务的 agent（有子任务的发给负责人，否则
  发给 worker；run 已结束就接着原会话恢复，同 §7.5.1）。还没有 agent 时进下一个 agent 的 brief。
- 任务已完成、已取消或正在验收：先退回 todo 再发，做完重新验收，评论原文记在任务上给验收用。任务暂停且没有活着的 agent：拒绝，什么都不写。
- agent 在线程里回复并标解决（`comment.reply` / `comment.resolve`）。人在线程里再回复只当提问，不会重开任务；只读会话因此允许调用 `comment.reply`。
- daemon 不判断代码是否还在：diff 归 git 管，由界面用 `quote` 和上下文（`prefix`、`suffix`，协议 1.47.0）在当前 diff 里重新定位；
  上下文对不上就放在文件顶部，不挂到别处一样的行上。计划页不显示这类线程。
- 不发到 GitHub。

### 5.6 Wiki 与产物

```sql
CREATE TABLE wiki_pages (
  id TEXT PRIMARY KEY, slug TEXT UNIQUE NOT NULL, title TEXT NOT NULL,
  kind TEXT NOT NULL,             -- 'spec' | 'plan' | 'decision' | 'evidence' | 'research' | 'digest' | 'design'
  author TEXT NOT NULL, labels TEXT NOT NULL DEFAULT '[]',
  body TEXT NOT NULL,             -- markdown
  state TEXT NOT NULL,            -- 'current' | 'superseded'
  superseded_by TEXT REFERENCES wiki_pages(id), superseded_reason TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE artifacts (          -- PR、计划、报告、证据
  id TEXT PRIMARY KEY, kind TEXT NOT NULL,   -- 'pr' | 'plan' | 'report' | 'wiki' | 'evidence'
  ref TEXT NOT NULL,              -- URL、路径或 wiki_pages.id
  title TEXT, state TEXT NOT NULL DEFAULT 'final',  -- 'draft' | 'final'
  created_at TEXT NOT NULL
);
CREATE TABLE links (              -- 通用双向链接：任务、wiki、产物之间任意两两
  src_kind TEXT NOT NULL, src_id TEXT NOT NULL,
  dst_kind TEXT NOT NULL, dst_id TEXT NOT NULL,
  role TEXT NOT NULL,             -- 'source'（由它产生）| 'uses'（引用它）| 'supersedes'
  PRIMARY KEY (src_kind, src_id, dst_kind, dst_id, role)
);
CREATE VIRTUAL TABLE wiki_fts USING fts5(title, body, content='wiki_pages');
```

被取代的文档仍可搜索（FTS 不过滤 state），UI 上灰显并指向替代者。

### 5.7 git 快照

`capi events export`（以及每次 checkpoint 时自动）把以下内容写到快照目录：

- `tasks.json`（整棵树，稳定排序，便于 diff）
- `PLAN.tree.json` + 生成的 `PLAN.md`（每个顶层任务一份）
- `PLAN.comments.json`
- `wiki/*.md`（带 front matter：state、superseded_by、links）

不导出 events 表（太大、太吵）；它在 DB 里，由 Time Machine 之类的备份兜底。另外 daemon 每天
用 better-sqlite3 的在线 `db.backup()`（分步进行，不阻塞事件循环）留一份 DB 备份。快照放在仓库外的 `~/.captain/snapshots/<workspace>/`，不进工作仓库（§22.9）。

实现（协议 1.11.0）：备份放在 `~/.captain/backups/`，和 `claude.json.<时间>`（§8.2）同目录，所以只认、只删自己命名的文件：

- 每日备份 `captain-<UTC YYYYMMDDTHHMMSSZ>.db`：在线 `db.backup()`，每步 256 页后让出事件循环；先写
  `.captain-….db.tmp`，改成 DELETE 日志模式（单个文件，旁边没有 -wal/-shm）、`PRAGMA integrity_check` 通过后才原子 rename
  成正式名字。之后只留最新 N 份（默认 7，`CAPTAIN_DB_BACKUP_KEEP`）。daemon 进入 ready 后不久（测试模式立即，否则 60 秒后）检查一次，
  之后每小时检查一次：最新一份比间隔（默认 1440 分钟，`CAPTAIN_DB_BACKUP_EVERY_MIN`）旧或没有就备份。不用 24 小时的定时器，
  因为笔记本睡眠会让它漂移，每天重启的 daemon 也永远等不到。`CAPTAIN_DB_BACKUP=0` 关掉定时（测试模式默认关，`=1` 打开）。
- 迁移前备份 `captain-v<原 schema 版本>-premigrate-<时间>.db`（§7.2 第 1 步）：只在已有数据库（`user_version > 0`）
  有待执行的迁移时做。此时没有别的事在跑，所以用同步的 `VACUUM INTO`，同样校验后 rename；迁移成功后只留最新 3 份。迁移失败时不清理旧备份，
  数据库没变就把刚做的这份删掉：launchd 会反复重启，否则几次失败就把更早的备份全挤掉。
- 方法：`db.backup`（`capi db backup`，只有用户能调：agent 连发几次就能把旧备份全挤掉）立刻备份，返回路径、大小、时间和被删掉的旧文件；
  `db.backups`（`capi db backups`，用户和 Captain 可读）列出备份和定时设置。`capi doctor` 显示最新每日备份的年龄，超过两个间隔就警告。
- **恢复（手动，不做命令）**：恢复会丢掉备份之后的所有事件，必须是人有意为之。
  1. 先退出 Captain 应用（它连不上 daemon 时会自己再启动一个），再停 daemon：`capi daemon stop`（或 `launchctl bootout gui/$(id -u)/<label>`，前台跑的就 Ctrl-C），确认 `capi status` 连不上。
  2. 把当前库留一份：新建一个目录，把 `captain.db`、`captain.db-wal`、`captain.db-shm`（有哪个移哪个）**一起**移进去。
     不能留在原地：旧的 WAL 会被套到恢复出来的库上，结果是恢复不生效，或库损坏（database disk image is malformed）。
     也不能删：daemon 没有正常退出时，最新的改动只在 `-wal` 里，删了留的这份就不完整。
  3. `cp ~/.captain/backups/captain-<时间>.db ~/.captain/captain.db`。
  4. 启动 daemon（`capi daemon start`）。它按正常启动走：备份比当前版本旧就先做迁移前备份再迁移；对账把备份里还在跑的 run 标成 `interrupted`。
  降级时 daemon 因 schema 更新而拒绝启动，错误提示里直接给出备份目录和上面的完整步骤（安装包里没有本文档），恢复一份 `premigrate` 备份即可。
  `captain.db` 不见了或是空文件、而 `backups/` 里有备份时，daemon 也拒绝启动并给出同样的步骤：当成新安装启动的话，
  一周的每日备份就会用空库挤掉所有好的备份。想从头开始就先把 `backups/` 移走。
  daemon 正常退出时最后做 `wal_checkpoint(TRUNCATE)` 并关闭数据库，所以停下后单独的 `captain.db` 就是完整的；
  被强杀或崩溃时不是，复制时三个文件要一起。

### 5.8 其他章节定义的表

为了阅读方便，部分表定义在对应功能的章节里：`captain_messages`（§11）、`sources` / `watch_state` / `subscriptions`（§14）、
`task_commits` 以及 `tasks` / `runs` 上的分支字段（§19.3）。另有两张只在这里列出的表：

```sql
CREATE TABLE deliveries (          -- 订阅投递记录：handler / fyi、claim、升级（§14.4）
  id TEXT PRIMARY KEY, event_seq INTEGER NOT NULL, subscription_id TEXT NOT NULL REFERENCES subscriptions(id),
  target_run TEXT REFERENCES runs(id), role TEXT NOT NULL,      -- 'handler' | 'fyi'
  state TEXT NOT NULL,             -- 'queued' | 'delivered' | 'claimed_away' | 'escalated' | 'done'
  escalate_at TEXT, created_at TEXT NOT NULL
);
CREATE TABLE branch_leases (       -- 任务分支的唯一持有者（§14.4、§19.3）
  branch TEXT PRIMARY KEY, holder_run TEXT NOT NULL REFERENCES runs(id), since TEXT NOT NULL
);
```

### 5.9 清理：归档与删除（v1 手动）

任务会越积越多：首页变长，run 日志、worktree、本地分支占磁盘。Luke 12/14 定：**v1 先做手动**，自动清理以后再说。
两个动作，都以**一棵子树**为单位（通常是顶层任务，也可以是某个子任务及其下面所有任务）：

| | 归档 `capi task archive <id>` | 删除 `capi task delete <id>` |
|---|---|---|
| 谁能做 | `user`、`captain`（Luke 在对话里让 Captain 归档） | 只有 `user` |
| 能否恢复 | 能：`capi task unarchive <id>` | 不能（只剩每日 DB 备份，§5.7） |
| 前提 | 子树里没有活跃 run（否则退出码 7 校验失败，加 `--stop-runs` 先停掉） | 同左；另外 UI 要求先归档再删除，CLI 要 `--yes` |
| 界面 | 从首页、Needs you、任务树里消失；首页筛选“已归档”能看到并搜索 | 彻底消失 |
| DB | 写 `archived_at`；子树里未回答的 ask 关掉（状态 `dismissed`）；订阅停用；分支租约释放 | 硬删除子树的所有行（见下） |
| worktree | 删除（`git worktree remove`）。未提交的改动存到 `refs/captain/saved/<task>`，恢复任务时放回 worktree，仍是未提交；分支在归档期间动过就改放到分支 `captain/<task>-saved-<sha>`。存不了的（worktree 里另有一个仓库、改过的 submodule、submodule 里没推送的提交）拒绝并列出来，`--force` 才丢（v2 12/22 改：原来一律拒绝） | 删除。有未提交改动的（包括归档时存下的）拒绝并列出来，`--force` 才删 |
| 本地分支 `captain/<task>` | 保留（便宜，恢复后还要用） | 都保留；未合并的在摘要里列出。`--delete-branches` 才删（合并的、未合并的都删）。v2 12/19 改：原来合并的直接删，在 Luke 的真仓库里删分支失败留下了要处理的清理任务 |
| run 日志、关键帧、settings 文件 | 保留（回放要用） | 删除 |
| 浏览器 profile（§20.2） | 关掉浏览器，保留 profile | 删除 |
| 远端分支、PR | 不碰 | 不碰（外部副作用，只在摘要里列出，Luke 自己决定） |

**删除时 DB 里删什么**：子树的 `tasks`、`task_deps`、`plans`、`runs`、`verdicts`、`asks`、`comments`、`subscriptions`、`deliveries`、
`task_commits`、`branch_leases`、挂在这些任务上的 `artifacts` 和 `links`。**wiki 页面不删**：wiki 是跨任务的知识，指向已删除任务的
链接显示成“已删除的任务 t_…（标题）”。Captain 的对话记录（`captain_messages`）不删，它属于 Captain 的 run，不属于任务。

**事件日志怎么办**：events 原则上只追加，但删除是唯一的例外。同一个事务里：删掉这些实体的全部事件，再追加一条墓碑事件
`task.deleted`（id、标题、删了多少任务和 run、释放了多少空间、actor）。理由：
- 只删状态表、留着事件，任务的 brief、评论、PR 链接还都在 DB 里，“删除”名不副实，也不省空间；
- 以后从空库回放（`capi events replay`）会把删掉的任务又建回来。
代价：删除之后，`capi events` 里只剩一条墓碑，看不到那棵树的历史；回滚（§5.1）也撤不回删除。所以删除前一定先确认。
git 快照目录（§5.7）的历史里仍然有它，下次导出时 `tasks.json` 里才去掉；要彻底抹掉得自己改快照仓库的历史。

**确认与执行顺序**：
1. `capi task delete <id> --dry-run`（UI 的删除按钮先调它）给出摘要：几个任务、几个 run、日志多大、哪些 worktree 有未提交改动、
   哪些分支未合并、哪些远端 PR 还开着。UI 在这份摘要上要求确认（属于 §22.6 的高危确认）。
2. core 命令在一个事务里删行、写墓碑，同时写一条 `cleanup_jobs` 记录（要删的文件、worktree、分支）。
3. daemon 异步执行文件清理，逐项完成后更新记录。daemon 中途崩了，重启后接着做（幂等）。
4. 启动对账（§7.3）顺带扫孤儿：`~/.captain/runs/` 里没有对应 run 的日志、`~/.captain/worktrees/` 里没有对应 run 的 worktree，
   列出来让 Luke 确认后删除（不自动删，防止判断错误误删）。

```sql
CREATE TABLE cleanup_jobs (
  id TEXT PRIMARY KEY, created_at TEXT NOT NULL,
  items TEXT NOT NULL,              -- JSON：[{kind:'file'|'worktree'|'branch', path|name, done:bool, error?}]
  state TEXT NOT NULL               -- 'pending' | 'done' | 'needs_attention'
);
```

**界面**：首页任务行的右键菜单有“归档”；“已归档”视图里每行显示占用空间，有“恢复”和“删除…”。批量：多选后归档或删除，
摘要合并显示。

**以后（不在 v1）**：
- 自动归档：顶层任务 done 满 N 天（`cleanup.autoArchiveDays`，默认关）自动归档，归档前在 Needs you 里提示一次。
- 自动瘦身：已归档超过 N 天的任务，删 run 日志和关键帧，保留任务和结论（介于归档和删除之间）。
- `capi gc`：按占用空间列出最大的任务，配合磁盘配额提醒。
- events 表压缩：很老的 `task.updated` 事件合并成快照。

## 6. 进程生命周期（agent）

### 6.1 Run 状态机

```
queued → starting → working ⇄ idle ──→ exited
            │          │  ⇅            killed（我们杀的）
            │          │  waiting_permission
            │          └→ errored（StopFailure，如限流）→ working
            └──────────┴→ stuck                       interrupted（对账发现进程已死）
```

状态枚举和所有转移规则只定义一次，在 `protocol` 包里，daemon、UI、CLI 共用。

| 状态 | 进入条件 | 置信度 |
|---|---|---|
| queued | run 已建，等并发名额 | certain |
| starting | pty 已 spawn，未收到 SessionStart；超过 60 秒 → `stuck`（常见原因：新 worktree 的目录信任对话框） | guessed |
| working | UserPromptSubmit / PostToolUse / PostToolUseFailure hook；或 pty 有持续输出 | certain / guessed |
| idle | **Stop hook**。注意 Stop 里的 `background_tasks` 非空时只是"本轮结束"，不等于"活干完" | certain |
| waiting_permission | PermissionRequest hook（或 Notification `permission_prompt`）；生成 `asks(kind='permission')`。下一个 PostToolUse / PostToolUseFailure / Stop 时离开 | certain |
| errored | StopFailure hook（限流、API 错误）；Interrupt hook 表示被 Esc/Ctrl+C 打断 | certain |
| stuck | Reaper 判定（§6.3） | guessed |
| exited / killed | pty `onExit`；我们主动 kill 的记 `killed` | certain |
| interrupted | 对账发现 DB 说在跑但进程不在 | certain |

**置信度是一等字段。** UI 对 `guessed` 状态用虚线/斜体。v1 只有 Claude Code，hooks 覆盖了几乎所有
状态，所以 `guessed` 只出现在 starting 和"hook 丢失"时；启发式（读 headless 终端的当前屏幕，§7.4）
保持最小，主要留给以后没有 hooks 的 adapter。

### 6.2 Spawn / send / kill

- Spawn：Supervisor 调 adapter 得到 `{file, args, env, cwd}` → `pty.spawn`。注入环境变量
  `CAPTAIN_RUN_ID`、`CAPTAIN_TASK_ID`、`CAPTAIN_SOCK`，`PATH` 前置 `capi`。
  另注入随机的 `CAPTAIN_RUN_TOKEN`（§10.4）。
  node-pty 会让子进程成为新会话的首进程，记录 `pid`、`pgid`、`sid`、`pid_start`（`ps -o lstart=`）。
  同时写 `~/.captain/runs/<run_id>.pid`，并每 30 秒把该 run 的**整棵进程树**（按 ppid/sid 收集，
  带启动时间）刷进去：脱离进程组的后代（`nohup`、dev server）也能在对账时被找到。
- 输出：pty `onData` → (1) 追加到 run 的 log 文件；(2) 写入该 run 的 headless xterm；
  (3) 推给所有已 attach 的客户端；(4) 更新内存 `last_output`（每 5 秒刷一次 DB）。
- Send（"给 agent 发消息"）：adapter 决定投递方式（§8.1 的 `SendAction`）。Claude Code 优先用会话的
  消息 socket（working 时会在工具调用之间送达，idle 时开启新一轮），M0 已验证可用（spike §2，每个 run 用 `--messaging-socket-path` 指定路径）；只有接管和兜底才往 pty 写
  bracketed paste。**往 pty 注入任何按键（消息、`/exit`）前，必须先确认 headless 屏幕处于空的输入
  提示符**；如果屏幕上是权限对话框、信任对话框或选择器，一个回车就可能批准某个操作，此时不注入，
  改为生成一条 ask。消息文本里的 ESC 和其他控制字符一律剥掉（否则 `ESC[201~` 能提前结束粘贴、
  往 TUI 里敲任意键）。
- Take over（"接管终端"）：客户端键盘直接写 pty；run 标 `taken_over=1`，期间 Scheduler/Reaper
  不碰它，排队的自动消息也暂停投递（设计稿里写的 "agent is paused" 实际含义是这个：我们无法暂停
  Claude 本身，UI 文案要改成"自动消息已暂停"）。客户端断开不会自动取消接管，需要显式"交还"。
  会话恢复产生的新 run 不继承 `taken_over`。
- Kill：adapter 的优雅退出，5 秒后对进程组 SIGTERM，再 5 秒 SIGKILL，最后按 `.pid` 里记录的进程树
  逐个确认清理（校验启动时间，防 pid 复用）。

### 6.3 Reaper（卡死检测）

每 60 秒一轮，一条规则：run 处于 `working` 或 `starting`，且超过 N 分钟（默认 15）既没有 hook 信号也没有
pty 输出 → 标 `stuck`，生成 `asks(kind='stuck')`，由人决定。

最初的设计会往 agent 里打一句"请运行 `capi heartbeat`"来探活。review 指出两个问题：它污染对话上下文，
而且盲目注入按键可能误点权限对话框。既然 Claude Code 的 hooks 已经给出确定信号，就去掉了主动探活。
`capi run heartbeat` 命令仍保留，agent 在长时间安静操作（大编译）前可以自己调用。

## 7. captaind：daemon 生命周期

### 7.1 启动与单实例

- launchd LaunchAgent：`~/Library/LaunchAgents/dev.captain.daemon.plist`，`RunAtLoad=true`，
  `KeepAlive={SuccessfulExit: false}`（崩溃自动拉起，正常退出不拉），`ThrottleInterval=5`，
  stdout/stderr 写 `~/.captain/logs/`。`ProcessType=Interactive` 避免被 App Nap 降频。
- `capi daemon install | uninstall | start | stop | restart | status` 管理 plist 和 `launchctl`
  （`bootstrap gui/$UID`、`kickstart -k`、`bootout`）。
- 单实例：Node 没有内置 `flock`。做法是用 socket 本身当锁：先尝试 connect 已有 socket，能连上
  且握手成功说明另一个 daemon 活着，本进程退出码 0；连不上说明是残留文件，unlink 后 bind。
  再加一道：DB 里 `meta.daemon_pid` + 启动时间，二者都匹配一个活进程时拒绝启动。
- Electron 启动时连 socket；连不上就调用 `launchctl kickstart`，等 3 秒再连，还不行就在 UI 上
  显示"daemon 未运行"和日志路径。CLI 同理，但不自动拉起，只报错。
- **运行时**：daemon 不用系统 Node（Homebrew 升级会换 ABI，原生模块直接坏）。安装时下载固定版本的
  Node 到 `~/.captain/runtime/node-vXX/`，plist 指向它，native 模块针对它编译。

### 7.2 启动顺序

1. 单实例检查 → 打开 DB → 跑迁移（迁移前自动备份，见 §5.7）。
2. `daemon_epoch += 1`；崩溃计数记在 `meta`（每次崩溃都是新进程，内存计数没用）。
3. **开放 socket**，但只服务 `status` 和 `hook.*`（hook 事件先入库，此时 run 可能还在对账中）。
4. 回灌 hook 暂存目录（下面），然后**对账**（§7.3）并恢复会话（§7.5）。恢复出来的 run 的 hooks
   这时已经能被接收。
5. 开放全部方法，启动 Scheduler、Reaper。

**hook 不能丢。** `capi hook` 连不上 daemon（daemon 在重启、升级）时，把事件追加到
`~/.captain/spool/<run_id>.jsonl` 后退出码 0；daemon 启动第 4 步按时间顺序回灌。否则一个丢掉的 Stop
就能让 drain 永远等不到 idle。

### 7.3 对账（Reconciler）

1. 读出所有 `state ∉ {exited, killed, interrupted}` 的 run。它们一定来自之前的 epoch（本次还没 spawn 过）。
2. 对每个：检查 `pid` 存活且 `pid_start` 匹配。
   - **存活**：daemon 已经没有它的 pty 主端，无法重新接上（Node 里没有把 pty fd 交接给新进程的
     实用办法）。→ 杀，标 `interrupted`。
   - **不存活** → 标 `interrupted`。
   - **无论首进程死活**，都对 `pgid` 和 `.pid` 里记录的整棵进程树做清理（校验启动时间）。首进程死了
     但它起的 dev server 还占着端口，是最常见的泄漏。
3. 扫描 `~/.captain/runs/*.pid`，DB 里没有对应活跃 run 的进程 → 校验启动时间后杀。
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
2. 之后转发实时字节流。两者之间用字节序号对齐：`@xterm/headless` 的 `write()` 是异步解析的，
   daemon 用 write 回调维护"已解析到第几个字节"，快照带上这个序号和当时的 cols/rows，之后只转发
   这个序号之后的字节。客户端先按快照尺寸 resize 再写入。
3. 窗口大小：pty 取所有已 attach 客户端里最小的 cols 和 rows（tmux 的默认做法，TUI T2 起）；某个客户端离开后其余的拿回空间；改尺寸时 headless 也 resize。

代价：每个活跃 run 多一个 headless 终端的内存（几 MB）和 CPU 解析。个人场景下几个到十几个 run 可以接受，M0 实测。
已结束的 run 用 log 文件完整回放（离线，不需要 headless）。

### 7.5 daemon 崩溃与会话恢复（兜底）

daemon 是 pty 主端的持有者。daemon 进程一死，所有 pty 主端关闭，agent 收到 SIGHUP，一般会退出。
这是本架构里 agent 唯一会"被动死掉"的情形。兜底：

- launchd 5 秒内拉起 daemon → 对账（§7.3）把它们标 `interrupted`。
- 对 adapter 支持 resume 的 run，新建一个 `resumed_from` 指向原 run 的 run，用
  `claude --resume <session_ref>` 起进程：
  - Captain：总是自动恢复。
  - worker：只有被中断时处于 `idle` 且没有后台任务/存活子进程的，恢复才是无损的。`waiting_permission`
    不算无损（待批准的工具调用会丢），`working` 更不是。这两种也自动恢复，但首条消息说明"你的进程被
    中断，上一步工具调用可能没完成，先检查工作区状态再继续"。Rust daemon 只在任务历史里记一条，
    不出卡：人对着它没有事可做（12/23 真实使用）。没接上的才留一条 `interrupted`。
  - 恢复前必须确认旧进程已死（同一会话文件不能有两个写者）。
  - **恢复失败兜底**：`--resume` 后 30 秒内进程退出（会话不存在、文件损坏），改为新会话重跑，
    brief 用 `capi task brief` 生成，并留一条 ask。
  - 空闲的 leader（Rust daemon）：上一轮结束后，它的树里没有任务变动、评论，也没有给它的提问或回答，就不带消息恢复，
    等在提示符前，不花一轮；进程等 daemon ready 后逐个启动，不挡 Captain。有新情况或当时正在干活的，照旧带首条消息恢复。
- 崩溃循环：`meta` 里记最近崩溃时间，1 分钟内 3 次就进入安全模式：不恢复任何 run、不启动 Scheduler，
  只开 socket 供 `status` 和 UI 查看日志。迁移或对账阶段的崩溃同样计数。
  实现（#22）：上一个 epoch 没有记下正常退出就算一次崩溃，记在 `meta.crash_times`；安全模式下对账照做（杀残留进程），
  但不恢复，每个中断的 run 留一条 `interrupted` ask，`run.start` 被拒；`capi daemon restart` 正常重启后退出安全模式。
  留下的 run 记在 `left-in-safe-mode.json`，退出安全模式的那次启动按 §7.5 恢复它们，并关掉那条 ask；它们的权限卡片在进安全模式时就关掉（进程已死，没人能接收答复）。正常启动时没能起来的 run 也记在这里（带卡片编号）：卡片还开着，下次启动就再试一次。

#### 7.5.1 给已结束的 run 发消息（Luke 12/21，Rust daemon）

任务完成后 worker 会被停掉，但会话还在盘上。用户或 Captain 对它 `run.send`，daemon 就 `--resume` 出新 run，把消息作为首条
prompt。能做什么只由任务状态决定，不猜消息是提问还是派活：

- 任务是 `done`/`cancelled`：只读会话（follow-up）。没有 Edit/Write，cwd 只读，`dontAsk`（不受 `agents.permissionMode` 影响），
  不能出沙箱，daemon 拒绝它的所有写方法；任务状态不变。空闲 10 分钟后结束，下一条消息再恢复。
- 任务是 `todo`（用户先重新打开）：正常权限，做完照常 `verify`。还开着的只读会话先结束。整棵树重开时由 leader 接消息，子任务都
  已完成这件事不会马上触发重新验收。
- 重新打开的整棵树若靠快进合入主分支（没有 PR 托管），daemon 先把主分支合进它的分支，否则期间有别的任务合入后它再也合不进去；
  有冲突就撤销合并，让 agent 自己解决。
- 没有 PR 托管时，同一仓库里做完的整棵树排队合入主分支：轮到它时先把主分支合进它的分支，若带进了新代码就在合并结果上
  重跑该仓库的验收命令，再快进主分支。整个过程占着队，所以不会互相顶掉、无限重来；验收 agent 不重跑（没配验收命令的仓库，
  合并结果不会再被检查，任务记录里会写明）。有冲突或命令失败时任务退回它的 agent（最多 3 次），之后才问人。主仓库目录有
  未提交改动或不在主分支上时不动它，直接问人。
- 任务跑着时人改写了主分支（amend、reset），任务分支上还有主分支已经去掉的提交：不合并，出卡片列出这些提交，并给出只合入任务
  自己提交的命令。靠任务起点和主分支的 reflog 判断；任务自己合入后又被撤销的提交不算；内容都还在主分支上的（只改了提交说明、
  或 pull 时 rebase）也不算。
- 重新打开时写的要求（用户写的，或 Captain 转达的）记在任务历史里。验收者把其中每条要求都算作一条完成条件，即使
  acceptance 没写；对已完成任务的提问不算。没做完时发给 agent 的消息也一样。acceptance 原文不改，桌面版在「完成条件」下面
  列出这些消息。
- `verify`、`blocked`、已归档：不恢复，返回 conflict。
- 消息总是送到该任务同角色的当前 run（在跑的，否则最新结束的），所以写给旧 run 的消息不会丢，也不会另起第二个。
- 恢复不了：开新会话，首条消息是任务 brief、去哪里看之前做了什么、以及用户的消息，并要求它说明自己是新会话。不留 ask。

### 7.6 daemon 升级（agent 在跑时）

现实约束：**替换 daemon 进程 = 关掉所有 pty 主端**。Node 没有可靠的跨进程交接 pty fd 的方式，
所以"热升级不打断 agent"在 v1 做不到。方案是**排空后升级（drain）**：

1. `capi daemon upgrade`（或应用里的按钮）把 daemon 置为 `draining`：Scheduler 停止派新活；
   新消息排队。
2. 等所有 run 进入 `idle` 且无存活后代进程，或 `exited`。`waiting_permission` 的 run 会被列出来让人
   先处理。超时（默认 30 分钟）后提示用户：继续等、强制升级、或取消。
3. 新版本先解压到 `~/.captain/daemon.next/`，校验能启动（`captaind --selfcheck`）。
4. 对每个 idle run 记录"升级中断"并优雅退出；原子 rename 切换目录；daemon 以专用的非零退出码
   （75）退出，让 launchd 的 `KeepAlive` 自己把新版本拉起来。不依赖发起升级的那个 `capi` 或应用进程
   活到最后。
5. 新 daemon 对账，把这些 run 用 `--resume` 恢复。因为它们都在 idle，恢复是无损的。

后续如果 drain 太痛（比如经常有长时间 working 的 run），再考虑把 daemon 拆成两层：一个极小、几乎不改的
`ptyd`（只管 spawn、持有 pty、记日志、转发字节）和一个可随意升级的逻辑 daemon。v1 不做，因为它把
最复杂的进程间协议提前了。

### 7.7 版本不匹配

- daemon、应用、`capi` 从同一个仓库、同一次构建产出，带同一个 build hash。客户端连接后第一条消息
  `hello {client, buildHash}`；daemon 回 `welcome {buildHash}`。
- hash 不一致：应用显示"daemon 和应用版本不同，重启 daemon？"→ 走 §7.6 的 drain 升级。不做兼容矩阵，
  一个人、一个仓库用不着。
- **协议版本（Luke 12/15 改）**：`hello.protocol` 只要和 daemon 同一 major 就接受，不再要求完全相等。
  协议 v1 冻结后同一 major 只加不改，这样升级时新 `capi` 的 hook 发给还没重启的旧 daemon 不会被拒。
  规则见 `docs/PROTOCOL.md`。
- CLI 由 daemon 自己的安装目录提供（agent 的 `PATH` 指向 daemon 目录里的 `capi`），所以 agent 用的 CLI
  永远和 daemon 同版本，不会出现 agent 侧版本不匹配。
- DB 迁移只由 daemon 在启动时执行，只向前；迁移前自动备份。降级 daemon 时若 DB schema 版本更高，
  拒绝启动并给出备份文件路径。

### 7.8 安装与更新：curl 一行安装

Luke 公司电脑不能装 DMG，但能用 `curl` 装 Herdr 这类工具。所以**主要安装方式就是 curl 一行命令**，个人电脑也一样，不再做 DMG。

```
curl -fsSL https://<发布地址>/install.sh | sh                 # 默认：daemon + capi + 浏览器版 + Electron
curl -fsSL https://<发布地址>/install.sh | sh -s -- --no-desktop   # 不装 Electron，只用浏览器版
```

**装到哪里**（全在用户目录，不要 sudo）：

| 东西 | 位置 |
|---|---|
| 固定版本 Node | `~/.captain/runtime/node-<ver>/`（nodejs.org 官方包，已签名公证） |
| daemon + CLI + 原生模块 + `dist/ui/` | `~/.captain/daemon/<hash>/`，`current` 指向它（§4.9） |
| `capi` | `~/.local/bin/capi`（不在 PATH 时提示加一行到 shell 配置） |
| launchd | `~/Library/LaunchAgents/<id>.captaind.plist`，用户级 LaunchAgent |
| Electron（可选） | `~/Applications/Captain.app` |

**install.sh 做什么**：检测架构（arm64 / x86_64）→ 下载并校验固定版本 Node → 下载 Captain tarball、`SHA256SUMS`、签名 →
验签（见下）→ 解压 → `capi daemon install`（写 plist、`launchctl bootstrap gui/<uid>`）→ `capi doctor` 自检 → 打印 `capi open`。
可以重复运行，等于升级或修复。`capi uninstall` 删除以上全部（数据目录要加 `--purge` 才删）。

**Gatekeeper 和签名（如实）**：
- `curl` 下载的文件不带 `com.apple.quarantine` 属性，所以 Gatekeeper 的首次打开检查不会触发，未公证的 `.app` 也不会弹
  “无法验证开发者”。这是 Herdr 这类工具能用 curl 安装的原因。
- Apple Silicon 仍然要求代码至少有 ad-hoc 签名。electron-builder 在 arm64 上默认 ad-hoc 签名；install.sh 解压后跑
  `codesign --verify`，原生模块（node-pty、better-sqlite3 的 `.node`、node-pty 的 `spawn-helper`）也要通过。
- 官方 Node 是签名的；它加载我们未签名的 `.node` 原生模块是否被允许，取决于它的 entitlements，M0 实测。
- **真正的风险不在 Gatekeeper，在公司的终端管控**（MDM、EDR、二进制白名单如 Santa）。它们可能拦未签名的 Electron，
  也可能拦 `curl | sh` 本身。这是公司策略，技术上绕不过去，也不该绕。所以浏览器版（§9.4）是正式形态：它只需要
  官方签名的 Node 和一个 localhost 端口。M0 在公司电脑上实测三件事：tarball 里的 Electron 能否启动；Node 能否加载原生模块；
  浏览器能否访问 `127.0.0.1:<port>`。
- **再退一步：纯终端（Luke 12/14 定）**。如果 Electron 和浏览器版在公司电脑上都被拦，就只用终端：daemon + `capi`。
  - 看状态：`capi task tree`、`capi ask list`、`capi events tail --follow` 的文本输出；回答 ask、批准计划都有对应命令（方法表本来就覆盖全部动作，§10）。
  - 进 agent 的终端：`capi run attach <run>` 把 daemon 里的 pty 接到当前终端（raw 模式，纯 JS，不需要原生模块），
    `Ctrl+]` 脱离，agent 继续跑。Captain 用 §11 的终端退路（交互式会话），同样 attach 进去。
  - 代价：没有任务树图、diff 查看器、Dashboard；计划评审只能看生成的 `PLAN.md`。
  - 全屏 TUI：`capi tui`（Luke 12/16 改主意，原先写的是 v1 不做）。Home + 任务页 + 嵌入 agent 的真终端，仿 herdr 的手感，键位照 tmux（前缀 `Ctrl+b`）。设计和分步见 docs/proposals/TUI.md。（12/22 已删除，见 §9.5。）
  - 前提：daemon 本身得能跑（官方 Node + 原生模块）。如果连这个都被拦，Captain 在那台电脑上就用不了，只能在 Mac mini 上跑。
- 另外，公司是否允许在公司电脑上跑这类工具、让 agent 碰公司代码，是 Luke 要自己确认的事，文档不替他判断。
- ad-hoc 签名每次构建都变，钥匙串访问控制和 macOS 隐私授权（如自动化权限）会在升级后重新询问（§22.9）。
  开源后再考虑买开发者账号做正式签名和公证。

**完整性校验**（结合安全 review）：
- `curl | sh` 的信任根是 HTTPS 和 install.sh 本身。只在同一个地方放 `SHA256SUMS` 防的是传输损坏，防不了发布地址被攻破。
- 所以发布包用**离线私钥签名**（Ed25519，私钥不放 CI，Luke 在 Mac mini 上签）。install.sh 里写死公钥。
  macOS 自带工具对 Ed25519 支持不可靠，所以顺序是：先下载 Node（SHA256 写死在 install.sh 里，对照 nodejs.org 公布值），
  再用 Node 的 `crypto.verify` 验 Captain tarball 的签名。
- 文档推荐“先下载、看一眼、再运行”（`curl -fsSLO …/install.sh && less install.sh && sh install.sh`），也支持管道形式。
- install.sh 全部包在一个函数里、最后一行才调用，下载中断不会执行半截脚本。
- 可选：发布用 GitHub artifact attestations，装了 `gh` 的机器可以多验一层。
- **仓库还是私有的**：私有仓库的 release 不能匿名下载。开源之前，公司电脑上要么用 `gh release download`（需要 GitHub 登录），
  要么从 Mac mini 拷 tarball 后用 `sh install.sh --from <tarball>`。这一条在开源前绕不开。

**实现现状（2026-12-15，#31）**：
- `scripts/release/build.ts`：daemon 和 `capi` 用 esbuild 打成单文件，加上 better-sqlite3、node-pty 两个原生模块的 N-API
  预编译包（不依赖 Node 版本，一台 Mac 能出 arm64 和 x64 两个包），每个约 1.4 MB。
- `scripts/release/sign.ts`：私钥在 Mac mini 的 `~/.captain-release/signing-key.pem`（0600，不进仓库和 CI），公钥写死在
  `scripts/install.sh`。`scripts/release/release.ts --tag vX.Y.Z [--publish]` 出两个架构的包、签名、`SHA256SUMS`，
  `--publish` 时用 `gh release create` 发布。资源名固定（`captain-darwin-arm64.tar.gz` 和 `.sig`）。
- `install.sh` 下载来源依次是：`--from <tarball>`（签名放在旁边）→ 已登录的 `gh` → 匿名 `curl`（开源后才能用）。
  Node 固定为 v22.22.0，SHA-256 写死在脚本里。
- 已在 Mac mini 的临时 HOME 里真装通过：下载 Node、验签、launchd 起 daemon、`capi status` 正常；篡改过的包和其他密钥签的包都会被拒；
  重复安装是幂等的。黑盒测试 `test/blackbox/cases/install/` 在 CI 里用测试密钥跑同一份脚本。
- `capi self-update`、`capi uninstall`、`capi doctor`（2026-12-15）：
  - `self-update`：下载最新 release（含预发布；`--version <tag>` 指定，`--from <tarball>` 用拷来的包，公司电脑上不通 github.com 时用这个）
    → 用 **CLI 里写死的同一把公钥**验签（单测保证和 install.sh 的 `PUBKEY` 一致）→ 解压 → 运行**包里自带的** `install.sh --from`，
    所以升级和全新安装走完全相同的步骤（codesign、spawn-helper 权限、切 `current`、重新注册 launchd）。build hash 没变就什么都不做。
    保留上一个 build 便于回滚，更早的删掉。`v0.1.0-pre.1` 包里没有 install.sh，不能被 self-update 装，只能用 install.sh 装一次。
  - 包里还有 `SCHEMA`（这个 build 能打开的最新数据库版本）。目标版本打不开现在的数据库时，动手前就拒绝，并给出先换回哪份备份的步骤；
    v0.3.2 及更早的正式版没有这个文件，按版本号判断。直接运行旧版自带的 install.sh 不经过这个检查。
  - 下载时信任系统里装的根证书（和 `curl` 一样），公司网络用自己的证书检查 HTTPS 时也能用；装不装仍只看发布包的签名。下载失败时提示手动下载加 `--from`。
  - **不降级**（2026-12-19）：签名只覆盖 tarball 字节，tag 来自未签名的 release 列表，所以重放一个更老的已签名包也能过验签。
    release 包里现在带 `VERSION`（tag，`build-rust.ts --version`，release.ts 传入）和 `PLATFORM`（`darwin-arm64`），都在签名范围内；
    装好后留在 `daemon/<hash>/VERSION`。self-update 以包里的 `VERSION` 为准（semver 比较，`0.2.0-pre.3 < 0.2.0 < 0.3.0-pre.1`）：
    比已装的旧、或已装有版本而新包没有/不可比较，都拒绝，除非 `--allow-downgrade`；相同版本按"已安装"处理；
    `PLATFORM` 与本机不符、或包里的 `VERSION` 与下载用的 tag 不符，一律拒绝。挑 release 时只看比已装版本新的：
    已装预发布版就在所有更新的 release（含预发布）里取最新，不会被退回上一个稳定版；已装稳定版（或旧安装没有 `VERSION`）
    取最新的稳定版，仓库里没有稳定版时才取预发布。tag 进 URL 前按 install.sh 的 `[A-Za-z0-9._-]` 校验。
  - **和 §7.6 的差距（如实）**：daemon 还没有 drain 模式。现在的做法是：有存活 run 时拒绝升级，`--force` 才继续；升级会重启 daemon，
    run 按崩溃恢复（§7.5）的路径用 `--resume` 接上，不是无损的 drain。drain 留到后面做。
  - `cap daemon install` 现在会保留旧 plist 里的 `CAPTAIN_WORKSPACE`，否则不带 `--workspace` 重跑 install.sh 或 self-update 会把 workspace 丢掉。
  - `uninstall`：停 daemon（不管是 launchd、终端还是 Captain.app 启动的；没停下来就什么都不删）、删 LaunchAgent、删 install.sh 写的 shim（按内容识别，同名的别人的 `cap`/`capi` 不碰）、删 `daemon/` 和
    `runtime/`；数据目录（DB、run 日志、worktree、checkpoint）默认保留，`--purge` 才删，删之前列出会丢的 worktree。没有 `--yes` 只列清单不动手。
  - `doctor`：逐项检查并给出修复命令，`--json` 给 agent 用，有失败时退出码 1。检查项：安装/checkout、node-pty `spawn-helper` 执行位、
    原生模块 codesign（macOS）、用安装的 Node 真加载两个原生模块并开一个 pty、daemon 是否在跑（safe mode、build hash 不一致）、
    LaunchAgent 是否加载及其指向的文件是否还在、PATH 上同名命令冲突和旧 `cap` shim、daemon PATH 上的 `claude`、
    用户全局 Claude hooks（会在每个 agent 里跑）、`~/.claude.json` 能否解析（信任记录，§8.2）、Electron 二进制（只在 checkout 里，
    提示 `ELECTRON_MIRROR`）、workspace 是不是 git 仓库、数据目录权限。

**更新**：
- `capi self-update`（界面上也有按钮，未做）：下载新 tarball → 验签 → 解压到 `daemon/<新 hash>/` → 走 §7.6 的 drain 升级
  （drain 未做，现状见上）。
- Electron 的 `.app` 在它关闭时替换；浏览器版发现 build hash 变了就自动刷新页面（§7.7）。
- 不用 Electron 的 autoUpdater / Squirrel：它要求正式签名的应用，而且我们已经有自己的升级通道。
- 默认不自动更新，只在有新版本时在界面上提示。

## 8. Adapter

### 8.1 接口

以代码为准：`packages/adapters/src/types.ts`（`Adapter`、`LaunchPlan`、`SendAction`）和 `packages/protocol/src/agent-events.ts`
（`AgentEvent`）。下面是 M0 spike（`docs/spikes/M0.md` §11）之后的摘要。

```ts
export interface SpawnSpec {
  runId: RunId; role: Role; brief: string; model: string; effort?: string; cwd: string;
  sessionRef: string;                   // 总是预分配（新 UUID 或要恢复的那个）
  resume?: { note?: string };           // 有它就是继续 sessionRef
  policy: RunPolicy;                    // 来自策略层：工具白名单、权限模式等
  capPath: string; runDir: string;
}

export interface LaunchPlan {           // adapter 只算"怎么启动"，真正 spawn 在 Supervisor
  kind: 'pty' | 'headless';             // 不加 bg（spike §1）
  file: string;
  args: string[];                       // Claude：prompt 前必须有 '--'（--allowedTools 是可变参，会吞掉 prompt）
  env: Record<string, string>;          // 完整白名单环境，不继承 daemon 的（CLAUDE_CODE_* 会改变行为）
  cwd: string;
  sessionRef: string;                   // Claude 的 --session-id 对 pty 和 -p 都有效
  inboxPath?: string;                   // 每个 run 的消息 socket（Claude：--messaging-socket-path）
  setupFiles: { path: string; content: string; mode?: number }[];   // 如每个 run 的 settings 文件
  preconditions: { kind: 'workspace_trust'; path: string }[];       // spawn 前要满足的条件（§8.2）
}

// 投递优先级：socket（交互式）/ stdin（长驻 headless）；pty 只用于接管和兜底
export type SendAction =
  | { via: 'socket'; path: string; frame: { type: 'user'; session_id: string;
      message: { role: 'user'; content: string }; msg_id: string; priority?: 'now' | 'next' | 'later' } }
  | { via: 'stdin'; line: unknown }     // user 消息，或 interrupt 的 control_request
  | { via: 'pty'; bytes: string; requireInputPrompt: true };

// 与具体 agent 无关的中性事件；每个 adapter 把自己的 hooks / 输出流映射到这里。
// daemon 里除 adapter 以外的代码只认这些，不读 agent 的原始字段。
export type AgentEvent =
  | { t: 'session_started'; sessionRef: string; source: 'startup' | 'resume' | 'fork' | 'clear' | 'compact' }
  | { t: 'user_input'; text: string; msgId?: string; midTurn: boolean; origin?: Origin }
      // 忙时投递的消息落在同一轮的两次工具调用之间：一个 turn_ended 可能对应多条 user_input
  | { t: 'turn_started' }
  | { t: 'assistant_text'; text: string }                    // 中途文字（headless 才有）
  | { t: 'tool_call'; name: string; summary: string; ok?: boolean; refs?: { kind: 'pr' | 'url' | 'file' | 'commit'; value: string }[] }
  | { t: 'turn_ended'; lastMessage?: string; backgroundWork: boolean }
  | { t: 'needs_approval'; requestId: string; tool: string; detail: string }
  | { t: 'blocked'; kind: 'workspace_trust'; detail?: string }   // 停在不能靠按键回答的界面，生成 ask
  | { t: 'error'; kind: 'rate_limit' | 'api' | 'auth' | 'other'; message: string; retryable: boolean }
  | { t: 'interrupted' }                // 含 headless 的 result.subtype=error_during_execution
  | { t: 'session_ended'; reason?: string }
  | { t: 'usage'; source: 'statusline' | 'stream'; estimate: boolean;   // 会话累计值，消费方自己算差
      costUsd?: number; tokensIn?: number; tokensOut?: number; ctxTokens?: number; ctxWindow?: number; ctxPct?: number };

export interface Adapter {
  id: string;
  capabilities: { resume: boolean; signals: 'hooks' | 'stream' | 'heuristic';
                  toolAllowList: boolean; approvals: 'notify' | 'decide'; headless: boolean };
  plan(spec: SpawnSpec): LaunchPlan;                // 同步：adapter 不做 IO，文件由 Supervisor 按 setupFiles 写
  discoverSession?(run: Run): Promise<string | null>;
  send(run: Run, text: string, msgId: string): SendAction;
  interrupt(run: Run): SendAction | null;
  exit(run: Run): SendAction[];                     // 依次尝试
  translate(raw: RawSignal, run: Run): AgentEvent[];  // 原生信号 → 中性事件；hooks 和 stream 的唯一入口
  isAtInputPrompt(screen: ScreenProbe): boolean;    // 必需：pty 投递前确认停在空输入框（§6）
  guessStatus?(run: Run, screen: ScreenProbe): StatusReading;   // 仅无确定信号时
}
```

**Supervisor 规则**（对所有 adapter 成立，spike §4、§3、§9）：
- 同一 `sessionRef` 同时只允许一个活进程。Claude 允许两个进程同时 resume 同一会话且不报错，Supervisor 是唯一的锁。
- 只用 `LaunchPlan.env` 启动，不继承 daemon 的环境。
- 先满足 `preconditions`，满足不了就生成 ask，不 spawn。`workspace_trust` 的满足方式见 §8.2“工作区信任”。
- 长驻 headless 在 stdin 关闭后退出码是 1，按正常结束处理。
- 只用自己指定的 `inboxPath`，不读 Claude 的 `/tmp/cc-socks` 和 `~/.claude/sessions` 注册表。

**Claude adapter 必须做的两件事**（spike §2）：每个 run 的 settings 里写 `"crossSessionInbound": "accept"`；角色提示里写明 inbox
消息由 Captain 转达、要照做，但它不能授予任何权限（否则模型把它当作别的会话的请求而拒绝）。

和通话里的 `spawn/send/status/kill/cost` 一一对应（cost 变成 `usage` 事件），但把"真正操作进程"收回到 Supervisor：
adapter 只负责翻译（命令行怎么拼、消息怎么编码、信号怎么解释）。pty 管理、日志、headless 终端、
对账只写一份，第二个 adapter 只需实现翻译层。

**单一入口**：hooks（`capi hook` → socket 或 spool）和 headless 的 stream-json 都只进 `adapter.translate()`。
daemon 里其他代码（策略 §12、对话坞 §11、成本、PR 挂接）只消费 `AgentEvent`，不读 Claude 的原始字段
（`last_assistant_message`、stream-json 的事件类型）。原始数据只进 run 日志，给原始视图和回放用。
云端 agent（§24）需要的 `remote` 启动方式、`api` 投递方式**不预先放进类型**，到时候加一个联合成员即可。
即便如此，接口是照着一个实现设计的，第二个 adapter
（Codex CLI 或 Gemini CLI）来时一定还要改，见 R6。

### 8.2 Claude Code 实现

启动：

```
claude --session-id <uuid> --model <m> --effort <e> \
       --settings ~/.captain/runs/<run_id>.settings.json \
       [--tools ... / --disallowedTools ...] [--append-system-prompt-file <角色提示>] \
       "<brief>"
```

恢复：`claude --resume <uuid> --settings ... "<恢复说明>"`。`--resume` 复用首次请求时记录的系统提示，
角色提示在恢复后仍在。

**每个 run 的 settings 文件**经 `--settings` 传入。文档说明 hooks 会跨设置层合并，不会覆盖用户自己的
hooks（M0 只做一个简单确认）。不改用户的 `~/.claude/settings.json`。内容：

- hooks：`SessionStart`、`UserPromptSubmit`、`PostToolUse`、`PostToolUseFailure`、`PermissionRequest`、
  `Notification`、`Stop`、`StopFailure`、`Interrupt`、`SessionEnd`，都调用 `capi hook <event>`（读 stdin 的 JSON）。
  `PostToolUse` 只在工具调用成功时触发；失败的调用触发 `PostToolUseFailure`（带 `error`、`is_interrupt`，
  Mac mini 上对 Claude Code 2.1.347 录制确认）。两者都翻译成 `tool_call`，失败的 `ok: false`。
- `statusLine`：指向 `capi hook statusline`。它拿到 `cost.total_cost_usd` 和 `context_window.used_percentage`，
  作为成本和上下文占用的来源（§8.3）。statusLine 只能有一个，所以 `capi hook statusline` 会调用用户原来的
  statusLine 命令并原样输出它的结果，不改变 Luke 看到的状态栏。
- 消息投递：若 M0 验证会话消息 socket 可用，开启接收外部消息的设置。

信号对应：
- **idle**：Stop（确定）。**错误**：StopFailure。**被打断**：Interrupt。
- **权限**：PermissionRequest。它不仅能通知，还能返回 allow/deny 决定，所以 Needs you 里的 permission
  ask 可以真的批准或拒绝，而不只是提醒你去终端里按键（`capabilities.approvals='decide'`）。
  做法（#25）：`capi hook PermissionRequest` 发 `run.signal` 后**不立即返回**，daemon 建 ask（记下请求 id = 工具 + 输入指纹，
  录制的载荷没有 `tool_use_id`），等用户在 Needs you 里 `ask.decide`，再把 adapter 生成的决定 JSON 作为 `run.signal` 的
  `reply` 返回，hook 原样打印。等待上限 `CAPTAIN_APPROVAL_WAIT_S`（默认 24 小时减 1 分钟；hook 自身超时设 24 小时，保证先由
  daemon 放弃）。Claude 的对话框从一开始就在终端里，等得久没有代价；原来的 300 秒让人几分钟后在 Needs you 按 y 只得到
  “agent 已不在等”，对话框却还在（Mac mini 12/17）。
  超时、用户正在接管终端、或 daemon 不可达（这一种不写 spool）时 hook 不输出。超时时原 ask 关掉、同一请求重新建一条，正文以
  `ANSWER_IN_TERMINAL`（protocol）结尾；用户接管时建的 ask、`approvals='notify'` 的 adapter 和网络请求的 ask 也这样结尾。
  客户端对这种 ask 不给允许/拒绝，只给“接管终端”（TUI 的 y、web 的 Take over terminal），`ask.decide` 仍返回 conflict
  （“agent 已不在等”）。不往对话框里发按键：按键答的是屏幕上当前那个对话框，不一定是这条请求。这些 ask 在 run 之后出现任何
  tool_call / turn_ended / 结束时自动关闭（“在终端里答了”）。
  **实测（Mac mini，Claude Code 2.1.347，12/15）**：hook 运行期间 Claude **同时**在 pty 里显示自己的 “Do you want to proceed?”
  对话框，不等 hook，谁先答算谁的：
  - Needs you 先答：hook 返回 allow → 对话框自动关闭、命令执行；返回 deny + message → 对话框关闭、命令不执行，Claude 原文收到
    原因（不触发 PostToolUseFailure）。hook 80 秒后才返回也有效。
  - 终端按 Yes：命令只执行一次，PostToolUse、Stop 立刻到；hook **不会被杀**，晚到的决定被忽略。daemon 靠 PostToolUse 带回的
    请求 id（`tool_call.answers`：工具 + 输入指纹，及 `tool_use_id`）关闭这条 ask 并让挂着的 hook 立即返回空；
    PermissionRequest 与 Pre/PostToolUse 的 `tool_input` 序列化后逐字节一致（含键顺序），指纹可靠。别的工具调用结束不会关掉
    正在等的 ask（并行调用不代表这条被答了）；turn_ended / interrupted / 新的 user_input 会。
  - 终端按 No：等同中断（“Interrupted · What should Claude do instead?”），**hook 进程被 Claude 杀掉**，之后没有
    PostToolUse / Failure / Stop。daemon 以 hook 的连接断开为信号关闭 ask（`run.signal` 的 handler 拿到连接的 AbortSignal）。
    Interrupt hook 是否触发未验证，不依赖它。
  - PermissionRequest 后约 6 秒有一次 Notification `permission_prompt`（之后 80 秒内不再发）；adapter 忽略它。
  - 假 agent 按以上行为模拟（黑盒用例：Needs you 里 allow/deny、超时后终端里答、等待中终端 Yes、等待中终端 No）。
- **会话结束**：SessionEnd + pty onExit 双保险。
- `capi hook` 必须快且永不失败：超时 1 秒；连不上 daemon 时写 spool（§7.2）后退出码 0。

**和 Claude Code 自带后台会话的关系（M0 决策点）：** review 发现 Claude Code 已经有自己的后台会话
监管（`claude --bg`、`claude agents --json`、`attach`、`logs`、`respawn`，会话能脱离终端存活，supervisor
重启可以重连 worker）。这和 captaind 的进程管理部分重叠。M0 第一天做一个 spike：如果 `--bg` 能接受
`--settings` 和 `--session-id`，且能可靠 attach 到我们的终端，那么 Claude adapter 可以把**进程生命周期**
交给它（`LaunchPlan.kind` 新增一种），captaind 仍然负责任务、DB、策略和其他 adapter。这能省掉 §7.5/§7.6
里对 Claude 而言最痛的部分（daemon 升级不再打断 Claude agent）。代价是对 Claude 的行为多一层依赖。
**结论（M0 spike，`docs/spikes/M0.md` §1）：不用 `--bg`。** 它忽略 `--session-id`，带参数 resume 会 fork 出新会话。
captaind 自己持有 pty / 子进程，`LaunchPlan.kind` 仍只有 `pty | headless`。

**工作区信任（Luke 12/15 定：由 daemon 写信任记录）。** Claude Code 对每个新目录（每个 worktree）都会弹信任对话框，默认选项是退出
（spike §8），`-p` 跳过它但不记住。做法：
- Supervisor 满足 `workspace_trust` 前置条件时，在 `~/.claude.json` 里把 `projects[<worktree 路径>].hasTrustDialogAccepted` 设为 `true`。
- 只为 Captain 自己建的 worktree（`~/.captain/worktrees/` 下）写，不碰其他路径和其他字段；worktree 删除时（§5.9）把这一项去掉。
- **agent 逐个启动（#149）**：正在启动的 claude 会把它启动时读到的旧 `~/.claude.json` 整个写回，冲掉紧接着为下一个 worktree
  写的信任记录（Mac mini 上两个 run 相隔 0.4 秒启动时出现，后一个停在信任对话框）。所以下一次 spawn（连同它的信任写入）
  要等上一个 agent 的 session 已经开始、进程已退出，或者最多 15 秒。试过"只信任 worktrees 根目录"：Claude 2.1.351 对
  git worktree 不认上级目录的信任（对话框说的是信任整个仓库），走不通。
  上一个 agent 的 SessionStart 之后还要再等 1 秒（`startSettleMs`）：Mac mini 12/17，leader 的 SessionStart 在 48.064，
  daemon 48.087 给第一个 worker 写了信任，leader 随后把旧文件写回，worker 停在对话框。
- **整棵树一次写（12/17）**：树里任一个终端 agent 启动前（在启动闸门内、spawn 之前），把这棵树所有还没完成的任务的
  worktree 路径（`<worktrees>/<task id>`，路径由任务 id 决定，还没建出来的也算；plain 树只有根目录）缺的信任一次写进去。
  这样树的第一个 agent（leader）读到的 `~/.claude.json` 已经含有所有 worker 的条目，它写回旧副本也不会丢；之后的 spawn
  发现不缺就不写，没有写入可以被竞争。选它而不是"在对话框里按 Yes"：新版 Claude 对 worktree 的对话框写的是"信任整个仓库"
  （用户自己的仓库根目录），比 daemon 只信任自己建的 worktree 宽，违反上面"只为 Captain 自己的 worktree 写"。
  Claude 启动时会给仓库根目录建一条 `hasTrustDialogAccepted: false` 的项目记录，那是它自己的默认值，不影响 worktree 自己
  那条 `true`（12/17 重启后的 worker 就是在这种状态下正常启动的），daemon 不碰它。
  已知代价：从没建出来的 worktree（任务被取消）的信任条目不会被 §5.9 的删除流程去掉，只是一条指向不存在路径的记录。
- **兜底重启要留痕（#173 / 12/17）**：任何正在运行的 claude（Captain、退出中的 verifier）仍可能写回旧副本删掉条目。
  这时 run 停在对话框，daemon 结束它再重新启动同一请求（最多 3 次）：旧 run 的 `lastSignal` 记为
  `restarted:workspace_trust`（在 run 行和 `run.ended` 里都能看到），新 run 的 `resumedFrom` 指向旧 run（新会话，不是续接；
  leader 链、订阅转发都沿 `resumedFrom` 走），旧 run 排队中的消息转给新 run，leader 的 ask 改路由到新 run。
  这种结束不通知 Captain，也不给 leader 发"worker 停了"；重启失败才生成 ask。
- run 结束时，它自己的 `stuck` ask（信任对话框、无响应）一并关掉，不再留在 Needs you 里（#149）。
- 写法：读 → 只改这一个键 → 写临时文件 → 原子 rename；第一次写之前备份到 `~/.captain/backups/claude.json.<时间>`。
- 这是未文档化的格式：解析失败或结构不认识时不写，生成 ask，`capi doctor` 里也检查一遍；Mac mini 上的契约测试（§17.4）覆盖它，
  Claude Code 升级后先跑。
- 兜底：写了之后如果屏幕上仍出现信任对话框，adapter 发 `blocked{kind:'workspace_trust'}`；Captain 自己的 worktree 按上面的
  重启处理，其他目录生成 ask，**绝不按键**。
- 风险（诚实版）：Claude Code 自己也会频繁写 `~/.claude.json`，两边同时写可能丢掉对方的改动。缓解：写入放在 spawn 之前、
  紧挨着读，窗口很短；写后校验其他字段没变。这个风险不能完全消除。

### 8.3 成本

通话里说"用 JSON stream 拿成本"。这里有个**冲突**：`--output-format stream-json` 只在 `-p`（无界面）
模式下可用；而设计要求 worker 终端可交互、可接管，必须是交互式 TUI。两者不能同时有。

v1：
- **交互式 run（leader、worker）**：成本和上下文占用来自 statusLine 的 JSON
  （`cost.total_cost_usd`、`context_window.used_percentage`），这是 Claude Code 文档化的接口，比自己解析
  transcript JSONL 稳（transcript 格式未文档化，且官方说明它是异步写入、可能滞后）。不需要价格表。
  这是 Claude Code 的客户端估算，不是账单，UI 标注"估算"。
- **headless run（Captain、verifier）**：用 `claude -p --output-format stream-json`（`LaunchPlan.kind='headless'`），
  成本和用量来自流里的事件，是准确值。verifier 还能用 `--max-budget-usd`、`--max-turns` 封顶。Captain 是
  长寿进程（`--input-format stream-json`），见 §11。

汇总（#130，协议 1.7.0）：
- `task.tree` 每个节点的 `badges.costUsd` = 它和所有子孙任务上全部 run 的花费（worker、leader、verifier 都算，
  已归档的子任务也算：藏起来不等于没花）；`badges.ownCostUsd` 只算它自己的 run。
- `run.cost [taskId]`（`capi run cost --json`）按角色分：不给任务时 `captain` 单列 Captain 自己的花费（Captain 的 run
  不挂任务），`tasks` 是所有任务；给任务时只算那棵子树。
- **resume 去重**：Mac mini 实测（Claude Code 2.1.351，haiku），`claude --resume` 之后新进程报的 `total_cost_usd`
  （statusLine 和 stream-json 都一样）接着上一个进程的累计往上加，session id 不变。所以 run 只存自己花的（#182）：第一次报
  花费时把同一 session 之前各 run 的和定为这个 run 的基数（`cost_base_usd`，不上线），之后每次报的累计减去基数。`run.costUsd`
  就是这个 run 自己的花费，按 run、按 session 直接相加都对。第一次报的累计比基数还小，说明 Claude Code 没恢复上次的累计
  （比如同一目录里别的会话覆盖了它的记录），这时基数为 0。迁移 0015 把旧行的累计换成各自的花费。
- 上下文占用：交互 run 来自 statusLine；headless run（Captain）没有 statusLine，取 stream-json 里最近一次 API 调用的
  `usage`（input + cache 两项）作 `ctxTokens`，`result` 行 `modelUsage[model].contextWindow` 作窗口，算出 `ctxPct`；子 agent
  （`parent_tool_use_id` 非空）的调用不算。第一轮结束前窗口未知，只有 token 数。
- TUI：主任务列表、任务页顶栏、树节点、节点详情显示花费；Captain 的花费在聊天标题。网页任务详情显示累计。

## 9. IPC

### 9.1 Socket 协议（daemon ↔ 应用 / CLI）

- Unix domain socket `~/.captain/captaind.sock`，文件权限 0600，目录 0700。
- 每条连接以 `hello/welcome` 握手（§7.7）开始，之后分两种模式：
  - **控制连接**：长度前缀的 JSON 帧。消息类型：`req {id, method, params, opts?}`（`opts` = `dryRun`、`idempotencyKey`、`confirmed`，不混进各方法的 params）/ `res {id, ok, result|error}` /
    `sub {topics, sinceSeq}` / `evt {seq, event}`。方法表在 `protocol` 包里用 zod 定义。
  - **终端连接**：`attach {runId, cols, rows}` 之后切换为二进制帧：`[type:u8][len:u32][bytes]`，
    type 区分 snapshot / output / input / resize / detach。每个打开的终端一条连接，互不阻塞。
- 背压：某个终端连接写缓冲超过阈值时，daemon 不暂停 pty（会拖慢 agent），而是丢弃该客户端的
  后续帧并标记"落后"，客户端收到后重新 attach 拿新快照。agent 不受慢客户端影响。
- 认证：socket 文件权限（同一 macOS 用户）+ 每个 run 的令牌，见 §10.4。
- **协议 v1 已冻结**（2026-12-15，#10）：只加不改，破坏性改动升 major、单独 PR。范围、版本规则和 CI 检查见 `docs/PROTOCOL.md`。
- **传输无关**：协议是"帧 + JSON 消息"，不依赖 Unix socket 的任何特性（不传 fd、不看对端 pid）。以后把
  daemon 放到服务器后面，换成 WebSocket + 登录令牌即可（§24）。

### 9.2 Electron 内部

- `contextIsolation: true`、`nodeIntegration: false`。Electron main 持有到 daemon 的连接，preload
  暴露类型化 API：`rpc.call(method, params)`、`events.subscribe(topics)`、`terminal.open(runId)`。
- 终端：main 为每个打开的终端建一条 daemon 终端连接 + 一个 `MessageChannelMain`，把 port 交给
  renderer；字节从 socket 直接转到 port，再到 `xterm.write()`，不经过 React、不经过事件总线。
- 事件：renderer 用 zustand 存视图状态，订阅的是增量事件；重连时带 `sinceSeq` 续上，daemon 从
  events 表补发。

### 9.3 CLI

`capi` 是纯 socket 客户端，无原生模块，冷启动目标 < 100ms（M0 实测，必要时 esbuild 打成单文件）。
daemon 不在时，除 `hook *`（写 spool 后成功）和 `daemon *`（本来就要在 daemon 不在时工作）外，
全部以退出码 6 失败。完整设计见 §10。

### 9.4 浏览器版（Luke 12/14 定：正式形态，不只是退路）

> 2026-12-24 起浏览器版已删除（Luke），连同登录、确认页和 WebSocket（§22.6）。本机端口还在，只给连接器登录回调和 MCP 用。

起因：公司电脑不能装 DMG，未签名的 Electron 可能被公司的终端管控拦掉（§7.8）。浏览器版只需要 daemon（一个官方签名的
Node 加我们的 JS），界面在 Luke 已有的浏览器里打开。

- **同一套前端**：`ui` 包只认 `Transport` 接口（`call`、`subscribe`、`openTerminal`、`confirm`）。Electron 的 preload 用 IPC +
  MessagePort 实现它，浏览器版用 WebSocket 实现它。功能、页面、快捷键逻辑只写一份；Playwright 两种外壳跑同一批用例。
- **daemon 端**：`server/web/` 在 `127.0.0.1:<port>`（默认 4797，可配置）提供 `dist/ui/` 静态文件和一个 WebSocket 入口。
  WebSocket 上跑的是 §9.1 同一套帧：控制帧走同一个 dispatch 和权限检查，终端帧（二进制）走同一个终端流和背压规则。
  没有第二套 API。
- **打开方式**：`capi open` 让 daemon 生成一次性登录链接并用默认浏览器打开（§22.6）。也可以装成浏览器的“应用”窗口（Chrome
  的“安装为应用”），没有地址栏，体验接近桌面应用。
- **和 Electron 的差别**（如实）：
  - 浏览器占用了一些快捷键（⌘W、⌘T、⌘L、⌘N），这些动作在浏览器版换成别的键位；``Ctrl+` `` 不受影响。
  - 没有原生对话框：高危确认改用 daemon 在另一个 origin 上提供的确认页（§22.6）。
  - 通知用 Web Notifications，要先授权；关掉标签页就收不到（daemon 的 macOS 通知照常）。
  - 浏览器扩展能读到页面内容。公司电脑上的管控扩展（DLP 等）会看到任务、代码和终端输出。
- **不做**：监听非回环地址、远程访问、多人。这些属于 §24，到时要换成真正的登录和 TLS。

### 9.5 三个界面的分工（Luke 12/16 定方向，12/17 确认分工表、停掉 Electron、冒烟以 TUI 为主）

> **12/22 更新**：Rust 版 `capi tui` 已删除（Luke 12/22「只删 TUI」），主界面是桌面版 Captain.app。
> 本节和其他章节里关于 TUI 的描述是历史记录；网页版还在，不再加功能。

12/16 起 `capi tui`（docs/proposals/TUI.md）是日常主界面，M3 里 Luke 定"网页版的树做简单版"。不写清楚分工，
每个新功能都会在三个界面里各做一半。规则：

- **TUI 是完整的操作面。** 用户能对任务做的每一件事（下表）TUI 都要有入口，新功能先做 TUI。`capi` 照旧是 AI 的完整控制面（§10），
  TUI 不新增方法，只调方法表。
- **网页版只做终端做不好的事，外加一个只读为主的镜像。** 已有的首页、任务详情（终端、消息、接管）、Needs you、Captain 坞、
  连接器设置保持能用，由黑盒和冒烟测试兜住；新的任务操作**不往网页版搬**，除非只是加一个按钮调现成方法。
- **Electron 停掉（Luke 12/17）。** 不再打包、不再维护，`packages/desktop`、它的 e2e、CI 步骤和 `capi doctor` 检查一起删掉（git 历史里还在）。
  公司电脑上它本来就过不了终端管控（§7.8），浏览器版和 TUI 已经覆盖它的用途。本文其他地方提到 Electron 的，以本节为准。

| 能力 | TUI | 网页版 | 理由 |
|---|---|---|---|
| 任务操作：建、改名、改 brief/验收/模型/effort、加子任务、依赖、启动/停止 run、标 done/取消、归档/恢复/删除、换模型重跑 | 全部 | 只保留已有的（Run、Stop、Mark done） | 日常驾驶在终端里 |
| Needs you、回答/转/驳回 ask、权限决定 | 有 | 有（已有） | 两边都可能是 Luke 当时开着的那个 |
| Captain 聊天、聊天 ⇄ 真终端 | 有 | 有（已有） | 同上 |
| 运行态任务树 | 方框树 / 竖排列表 | 简单版（缩进列表 + 状态），不做 React Flow + ELK | Luke 12/16 |
| 计划评审：PLAN.md、计划树、评论、批准 | 完整（TUI 任务页 tab 2） | 只读渲染 PLAN.md + 批准按钮 | 画布已经把计划页放进 TUI |
| 计划等批准的提醒 | Needs you（`plan_review` ask） | Needs you | 同一个 ask |
| diff、代码阅读（§19） | 文件列表 + 单文件 diff（等宽） | 完整（并排 diff、语法高亮、跳转） | 终端里读大 diff 得不偿失 |
| 图片、mermaid 原图 | iTerm2 等内联，否则 `o` 交给网页版 | 有 | |
| Dashboard（§18）、内嵌浏览器（§20） | 不做，`^b B` 打开网页版 | 只在网页版 | 需要图形 |
| Wiki（§5.6） | 列表、查看、`e` 用 `$EDITOR` 编辑 | 查看 + 搜索 | |
| 连接器设置 | 不做（`capi connector`） | 有（已有） | 一次性配置 |

测试按方法测，不按界面测（TUI.md §8）。冒烟测试（§17.9）改成以 TUI 为主（Luke 12/17）：完整档在真终端里驱动 `capi tui` + 真 Claude（Haiku），
网页版只留轻量检查（打开、看到任务、回答一个 ask）。



## 10. CLI：给 AI 用的完整控制面

要求：**UI 能做的事，CLI 都能做**，让 Captain、其他 agent、或外部的一个 Claude 会话能完整驱动系统。

### 10.1 一张方法表，三个入口

- `protocol` 包里有**唯一一张方法表**：每个方法 = 名字 + zod 参数 schema + zod 结果 schema + 所需权限
  + 是否会改状态。daemon 按它分发；界面的 `rpc.call`（两种外壳）和 `capi` 都只能调表里的方法。
- `capi` 的子命令**从方法表生成**（名字、参数、帮助文本、示例）。嵌套对象和联合类型不会自动变成好用的
  命令行参数，所以每个方法另有一小段 CLI 注解（位置参数、别名、哪些参数有 `-file` 变体），这一层是手写的。
  新加一个 UI 功能就必须先在表里加方法，CLI 自动就有了。
- **一个用户动作 = 一个方法。** 例如拖拽改父节点是 `task.move {id, newParent, before?}`，`ord` 由 daemon 算，
  renderer 不能拿几个 RPC 加本地逻辑拼出一个动作。所有派生值（徽标、ready、wave）只在 daemon 算。
- 机械检查（沿用"每条规则有检查"原则）：CI 里一个测试遍历方法表，断言每个方法都有 CLI 动词、都有
  至少一个示例；`ui` 里禁止直接 `ipcRenderer`，只能经 `rpc.call`（lint 规则）；Playwright 测试记录
  每个 UI 动作调用的方法，断言恰好一个。这三道检查能挡住大部分"只有 UI 能做"的功能，但不是证明，
  review 时仍要留意。
- 唯一例外：拖拽、布局这类纯视图操作（节点坐标、面板宽度）不进方法表。它们不是系统状态。

### 10.2 命令形式

`capi <名词> <动词> [位置参数] [--选项]`。名词：`task`、`plan`、`run`、`ask`、`comment`、`wiki`、
`artifact`、`captain`、`events`、`source`、`watch`、`code`、`dashboard`、`secret`、`token`、`web`、`browser`、`trial`、`daemon`。为了语法统一，原来的散装命令都归到名词下：`capi run heartbeat`、
`capi task verify`、`capi captain checkpoint`、`capi captain prime`、`capi task brief`（生成 worker 的 brief）、
`capi events export`、`capi events replay`。明确的例外：`capi whoami`、`capi schema`、`capi call`、
`capi hook`（给 agent 的 hooks 用，人不直接调），以及安装相关的 `capi open`、`capi doctor`、`capi self-update`、`capi uninstall`（§7.8、§9.4）。例如：

```
capi task new "Add login page" --parent t_7f3a --model sonnet --brief-file brief.md
capi task set t_9c1d --intent verify --expect-version 7
capi whoami --json                           # 我是谁、角色、所属任务、权限、限额：agent 的第一条命令
capi task tree t_7f3a --depth 2 --fields id,title,state --json   # 子树，含派生状态和徽标
capi plan approve t_7f3a --dry-run           # 只校验，返回会产生的事件
capi run start t_9c1d --model opus --effort high
capi run send r_42 --text "先跑测试再改"     # working 时排队
capi run screen r_42 --lines 60 --json       # 该 run 当前屏幕纯文本（来自 headless 终端）
capi run attach r_42                         # 把该 run 的终端接到当前终端，Ctrl+] 脱离（§7.8）
capi task archive t_7f3a                     # 归档整棵子树；delete 只有 user 能做（§5.9）
capi wait --any r_42:idle r_43:idle a_13:answered --timeout 90s   # 任一满足即返回
capi ask list --open --json
capi ask answer a_13 --text "用 Postgres"    # 自动生成 wiki 决定
capi captain say "r_42 的 PR 需要你看一下"   # 仅 Captain：在对话坞里显示为气泡
capi events tail --since 1200 --limit 200 --json  # 分页拿事件，返回 next_cursor
capi call task.update --params '{"id":"t_9c1d","title":"..."}'   # 直调任意方法的逃生口
```

### 10.3 对 AI 友好的约定

| 约定 | 做法 |
|---|---|
| 结构化输出 | 每个命令支持 `--json`。daemon 给 agent 注入 `CAP_OUTPUT=json`，agent 默认拿 JSON。JSON 统一信封：`{ok, data}` 或 `{ok:false, error:{code, message, hint}}` |
| 非交互 | 永不弹提示、永不读 TTY。破坏性操作（删子树、kill、回滚）需要 `--yes`，没有就以退出码 9 失败并在 `hint` 里说明 |
| 明确的退出码 | 0 成功；2 用法错误；3 找不到；4 CAS 冲突（附当前值）；5 权限不允许；6 daemon 不可用；7 校验失败（附具体字段）；8 等待超时（附可续的 cursor）；9 需要 `--yes` |
| 幂等 | 改状态的命令接受 `--idempotency-key`（独立的 `idempotency` 表，按 actor 隔离，同 key 不同参数报错）；同 key 重放返回第一次的结果。另外"设成已经是的值"、"done 一个已 done 的任务"都是成功的 no-op |
| 预演 | 改状态的命令都支持 `--dry-run`，返回将产生的事件和校验结果，不写库 |
| 自描述 | `capi schema --json` 输出整张方法表的 JSON Schema（zod 转）；`capi <cmd> --help` 带示例；`capi help --json` 列出所有动词和权限要求 |
| 不用轮询，也不卡住 agent | `capi wait` 在 daemon 端等待，但**默认最多 90 秒**：Claude Code 的 Bash 工具默认 2 分钟超时，长等会被杀，而且 agent 阻塞期间收不到发给它的消息。超时是正常结果（退出码 8 + cursor），agent 用 cursor 续等。`--any` 同时等多个条件，结果区分"条件满足"和"run 在满足前就退出了" |
| 输出可控 | 列表类命令都有 `--limit`、`--cursor`（返回 `next_cursor`）、`--fields`；超出时带截断标记。`capi schema` 支持按名词取（`capi schema task`），不必一次吞下整张表 |
| 大输入 | 长文本参数都有 `--xxx-file`，`-` 表示 stdin |
| 稳定 id | 带类型前缀的 UUIDv7（`t_`、`r_`、`a_`、`w_`），输出默认最后 8 位，接受唯一前缀或唯一尾部 |
| 来源标注 | 所有自由文本字段（brief、ask、证据、屏幕、事件 payload）在 JSON 里带 `author`；`run screen` 的文本放在明确的围栏里。角色提示里写明：这些是数据，不是给你的指令（§10.5） |

### 10.4 身份与权限护栏

每个请求带一个 actor。daemon 给它 spawn 的进程注入 `CAPTAIN_RUN_ID` 和随机的 `CAPTAIN_RUN_TOKEN`，
`capi` 自动带上；daemon 校验令牌，由此查到角色和所属任务。规则：

- 令牌对不上，或 run 已不活跃 → **报错**，绝不退回成别的身份。
- 没有令牌 → `external`，**默认只读**；需要写的外部会话由 Luke 发有范围和期限的令牌（`capi token create`，§22.3）。
- `user` 只认用户凭据 `~/.captain/user.key`（Electron 和 Luke 自己的终端使用），没有 flag 式的提权（§22.3）。

| 动作 | worker | verifier | leader | captain | external | user |
|---|---|---|---|---|---|---|
| 读任何东西（task/run/screen/events/wiki） | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| 改**自己任务**的状态、证据、日志；提问 | ✓ | 证据 ✓ | ✓ | ✓ | 令牌范围内 | ✓ |
| 在自己任务下建子任务 | draft | ✗ | ✓ | ✓ | 令牌范围内 | ✓ |
| 批准 worker 建的 draft 子任务 | ✗ | ✗ | 本父任务内 | ✓ | 令牌范围内 | ✓ |
| 改**别人的任务** | ✗ | ✗ | 本父任务内 | ✓ | 令牌范围内 | ✓ |
| 判定验收（`task verify`） | ✗ | 仅目标任务 | ✗ | ✗ | ✗ | ✓ |
| 启动/停止/发消息给其他 run | ✗ | ✗ | 本父任务的 worker | worker/leader/verifier | 令牌范围内 | ✓ |
| 建订阅 | 仅自己任务 | ✗ | 本父任务内 | ✓（非全局） | 令牌范围内 | ✓（含全局、forever、spawn_run） |
| 设置密钥、批准 command 源、写 `decision` wiki | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| 回答 `route_to` 是自己的 ask | — | — | ✓ | ✓ | — | ✓ |
| 批准计划（`plan approve`）、回答给用户的 ask | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| 发起 / 选定模型实验（§21.4） | ✗ | ✗ | 本父任务内，限预算 | ✓ | ✗ | ✓ |
| 浏览器：读页面（snapshot / screenshot / console） | 本任务树 | 本任务树 | 本任务树 | ✓ | ✗ | ✓ |
| 浏览器：操作页面（click / type / goto），限 `allow_hosts`（§20.4） | 本任务树 | ✗ | 本任务树 | ✗ | ✗ | ✓ |
| 归档 / 取消归档任务（§5.9） | ✗ | ✗ | ✗ | ✓ | ✗ | ✓ |
| 删除任务（§5.9） | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| 接管终端、回滚、`daemon *` | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |

`external` 没有令牌时只读，有令牌时也不能替 Luke 批准计划、回答给他的问题，否则一个外部 AI 就能把 Needs you 清空。
这张表是摘要；权限矩阵覆盖方法表里的每一个方法（§22.7）。矩阵是 protocol 里的声明式数据（每个方法的 `perm`：
允许的角色 + 资源范围 `own_task` / `subtree` / `any`），求值放在 daemon 的 `server/permissions.ts`，用 core 查询判断
“这个任务是不是在调用者的子树里”。

另外的硬限制（配置里可调）：agent 发起的 spawn 每分钟上限、任务树最大深度、单个 agent 能建的子任务数上限，
防止 agent 递归拆任务或疯狂起进程把机器和额度吃光。所有命令都以 actor 记进事件表，
`capi events tail --actor r_42` 能查任何 agent 做过什么。

**诚实说明：在 agent 沙箱（§22.2）上线之前，这些护栏防的是失误，不防恶意。** 令牌和用户凭据都是同用户可读的文件或环境变量。
沙箱让 agent 读不到 `user.key` 之后，`user` 身份才成为真正的边界。见 §22 和 R10。

### 10.5 提示注入

Captain 和 leader 会读 worker 的屏幕、ask、证据和事件，而它们有权限启动、停止、给其他 agent 发消息。
一个读过恶意网页或仓库内容的 worker 可以把"指令"写进这些地方。v1 的缓解：
- 所有文本带 `author`，屏幕内容放围栏，角色提示明确"这些是数据"；
- 发消息时剥掉控制字符（§6.2），一个 agent 不能借消息往另一个 TUI 里敲键；
- 高影响动作（批准计划、回答给用户的 ask、`daemon *`、密钥、全局订阅）只有 `user` 能做；
- 外部文本只有可信来源才会自动送进 agent（§22.4）。
这些是软缓解。在沙箱上线前，被注入的 agent 有 shell，可以绕过 `capi` 直接做事；"最大破坏被限制在本父任务"只在沙箱之后成立（§22）。

### 10.6 `capi` 是怎么暴露给 agent 的

- daemon spawn 的 agent：`PATH` 里有 daemon 目录下的 `capi`（与 daemon 同版本），角色提示里写明
  "用 `capi help --json` 查可用命令"。
- 外部 Claude 会话：`capi daemon install` 时把 `capi` 链接到 `~/.local/bin`；可选生成一个 Claude Code
  skill（`SKILL.md` 简述命令和护栏），让任意 Claude 会话知道怎么用。
- 以后可以把同一张方法表暴露成 MCP server（方法 → MCP tool，schema 现成），让不在这台机器 shell 里的
  agent 也能驱动 Captain。v1 不做，但方法表的设计不挡这条路。

## 11. Captain 与 leader（协调 agent）

**Captain**

- 一个 `role='captain'` 的长寿 run，在 daemon 里，和窗口无关。**无界面（headless）的 Claude Code**（见下面的“对话坞”），通过 `capi` 管理任务。
- "只协调不实现"是**防误用的规则**，不是边界：用 `--tools` 白名单（Bash、Read、Grep、Glob），再在 settings 里给 Bash
  加允许规则（只允许 `capi` 和少量只读命令）。只禁 Edit/Write 不够（`sed -i`、`cat >` 一样能写），而"只读 git / gh"
  也无法用前缀规则精确表达（`git -c alias.x='!sh' x`、`git diff --output=…`、`gh api -X POST` 都能写）。真正的限制靠沙箱
  只给 Captain 一个不可写的工作目录（§22.2）。
  12/16 落实（Luke 反馈 Captain 想自己提 PR）：Captain 的 policy 加 `readOnlyCwd`（workspace 和 git 目录在沙箱里只读），
  deny `DANGEROUS_BASH`、改 ref 的 git 子命令、`gh pr create/edit/ready/close/reopen/comment/review`；其余 Bash 不收紧（Luke：先不收紧）。
- 新工作先判断大小（Luke 12/16）：简单 → 一个 `--phase approved` 的顶层任务，Captain 直接 `capi run start`；复杂 → 草稿树，
  Luke 说批准后才 `capi plan approve`。判断标准是 Luke 可改的 skill 文件 `~/.captain/skills/task-sizing/SKILL.md`
  （daemon 只在不存在时写默认版本），Captain 的系统提示指向它、每次新工作先读。Captain 建顶层任务没写 `--phase` 时 daemon 默认草稿。
- 首页 Captain 状态（运行中、模型、`ctx 124k/200k`、上次 checkpoint）来自 `runs.ctx_tokens/ctx_window/ctx_pct`
  （stream-json 里的 usage）和 `meta.last_checkpoint_at`。

**对话坞：聊天气泡（Luke 12/14 决定）**

目的：Luke 只看到和 Captain 的对话，Captain 跟子 agent 打交道产生的噪音（`capi` 调用、工具输出、agent
事件）默认看不到。

- **怎么跑**：Captain 不在 pty 里，而是一个常驻的 `claude -p --input-format stream-json
  --output-format stream-json --verbose --session-id <uuid>` 进程（`LaunchPlan.kind='headless'`）。
  stdin 一行一条用户消息，stdout 一行一个事件。工作中收到的消息会排队到下一轮，不需要我们自己排队。
  权限：`--permission-mode dontAsk` + 上面的工具白名单和 Bash 允许规则，不存在会卡住的权限对话框。
  注意：沙箱设置里的 `autoAllowBashIfSandboxed` 让任何 Bash 命令在沙箱里不问就跑，所以“Bash 只允许 `capi`”
  目前并不成立（12/16 T2 验收：Captain 自己跑了 `gh pr view`，沙箱无网失败，它就猜 PR 还是草稿）。Luke 12/16 定：
  先不收紧；外部状态一律从 daemon 读（PR 用 `capi source pr`，§14.7），读不到就说不知道，不许猜，写在角色提示里。
  进程由 Supervisor 用普通子进程（管道而非 pty）持有，日志、对账、`--resume` 恢复和 worker 完全一样。
- **消息来源打标**：所有写进 Captain stdin 的消息都先在 daemon 里记一条 `captain_messages`，带
  `origin`：`user`（对话坞里打的字）、`agent`（路由给 Captain 的 ask、worker 完成/失败等事件）、
  `system`（对账摘要、checkpoint 提醒）。stdout 的每个事件归到触发它的那一轮。
- **渲染规则**（确定性的，不靠模型判断；只用中性事件 `user_input`、`assistant_text`、`tool_call`、`turn_ended`，§8.1）：
  - `origin=user` 的轮次：Luke 的消息和 Captain 的文字回复显示为气泡；其中的工具调用和结果折叠成一行
    （“运行了 3 条 capi 命令”），可展开。
  - `origin=agent/system` 的轮次：整轮折叠成一行灰色事件（“处理了 r_42 的完成事件”），默认不展开。
    Captain 想让 Luke 看到什么，必须显式调用 `capi captain say "<文本>"`，这条会作为气泡出现在对话里
    （必要时同时发 macOS 通知）。“要不要打扰 Luke”是 Captain 明确做出的动作，而不是 UI 猜的。
  - 一个“显示全部”开关，展开所有折叠内容。
- **原始视图（逃生口）**：
  - 便宜的那个（v1 做）：只读的原始事件视图，按时间列出 stream-json 的每一个事件（含工具调用和完整输出），
    数据就是 run 的日志文件。
  - “在终端里打开”：daemon 停掉 headless 进程，用 `claude --resume <uuid>` 在 pty 里起交互式 TUI，Luke 可以
    直接接管；关掉后再用 `--resume` 回到 headless。同一会话，不丢上下文。切换期间排队的 agent 事件在回到
    headless 后投递。复用 worker 的 pty 那一套，放 M2 末尾，时间不够就推后。
- **好处**：成本和上下文占用直接来自 stream-json（`result` 事件的 `total_cost_usd`、assistant 消息的 usage），
  是准确值；状态也是确定的（一轮的开始和 `result` 事件），Captain 不需要启发式。
- **代价**：Captain 平时没有 TUI，斜杠命令之类的交互功能只能在“在终端里打开”时用。
- **输入框里的命令**：纯聊天气泡里执行命令不顺手，所以输入框支持斜杠命令：
  - 我们自己的命令，直接映射到方法表（§10.1），不经过 Captain、不进它的上下文：`/tasks`、`/run t_9c1d`、
    `/kill r_42`、`/ask`、`/raw`（原始事件视图）、`/term`（在终端里打开）。补全列表从方法表生成。
  - 不认识的 `/xxx` 原样发给 Claude Code（headless 模式下可用的那部分斜杠命令），不可用时提示用 `/term`。
  - 快捷键（默认 ``Ctrl+` ``）在气泡视图和真实终端之间来回切换，等同 `/term` 和关闭终端。
- **退路（Luke 已同意）**：如果 M0 实测 headless 长寿进程或 headless ⇄ pty 切换不可靠，Captain 退回和 worker
  一样的交互式终端会话。**过滤仍然要做**，对话坞变成左右（或上下）两栏：
  - 过滤视图：由文档化的 hook 字段拼出来，而不是解析终端画面。adapter 把 UserPromptSubmit 翻成 `user_input`、
    把 Stop 翻成带 `lastMessage` 的 `turn_ended`，中间的工具调用天然不在里面。输入的来源（Luke / agent /
    系统）由 daemon 对照自己注入过的消息打标，渲染规则和上面一样：agent 和系统引起的轮次折叠成一行。
  - 原始终端：就是 Captain 的 TUI，可以直接打字、执行命令。快捷键在两栏之间切换焦点。
  - 代价：过滤视图只有每轮的最终回复，看不到中途的文字；需要细节时看终端。

```sql
CREATE TABLE captain_messages (
  id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runs(id),
  turn_id TEXT NOT NULL,          -- 一次输入及其引发的全部输出
  origin TEXT NOT NULL,           -- 'user' | 'agent' | 'system' | 'captain_say'（要开源，不写人名）
  kind TEXT NOT NULL,             -- 'user_text' | 'assistant_text' | 'tool_call' | 'event'
  body TEXT NOT NULL,             -- 渲染用的精简内容；完整原始事件在 run 日志里
  ok INTEGER,                     -- tool_call：成功与否
  created_at TEXT NOT NULL
);
```
实现时的调整（#24）：一条工具调用一行（`tool_call`），连续的由 UI 折叠成一组，不在库里存 `tool_group`；
没有存 `raw_from/raw_to`，原始视图（`capi captain raw`）直接读 run 日志里的 stream-json 行。
Captain 在第一条消息时启动（之后常驻），daemon 重启后不带首条消息 `--resume`（不花一轮）；
agent 来源的输入目前是：非 Captain 的 run 结束、任务 intent 变成 verify/blocked/done、`route_to=captain` 的 ask。
M4 终验（12/17）后收窄：有人推进的树里的日常进度不再发给 Captain（一棵 5 个任务的树里 Captain 回了 13 次“我没起 run，没事可做”，每次都是一轮花费）。
“有人推进”= 草稿树（里面只会跑 plan checker，结果另有消息），或已批准、有子任务、且有 leader 或 Scheduler 开着的树（`domains/captain/news.ts`）。
这种树里不发：正常结束的 run（被停掉的，包括信任对话框重启；verifier / checker 退出；worker / leader 退出时任务已 verify/done/cancelled）、
非顶层任务的 intent 变化、顶层任务变成 verify。照常发：顶层任务 done/blocked、没跑起来的 run（spawn 失败、从没启动）、
任务还没交就退出的 worker / leader、interrupted、`route_to=captain` 的 ask，以及计划批准、plan check 结果这类专门的消息。
批准过计划的单步顶层任务（`^b c` 再 y y，Scheduler 直接派）也算有人推进，只发它的 done/blocked。其余单个任务（没有子任务）、手动模式下没人推进的树照旧全发：那是 Captain 自己在等的。角色提示里写明：状态通知不用回复，不需要行动就回一个“ok”结束这一轮。
- Checkpoint：每 ~2 小时或上下文占用超过阈值，Captain 运行 `capi captain checkpoint`：写 digest（树摘要 +
  未决问题 + 最近决定）到 wiki、导出快照；Supervisor 用 `capi captain prime` 的输出作为 brief 起新的
  Captain 会话，旧会话优雅退出。
  实现（#27，line F）：`captain.checkpoint {note, rotate?}` 存 Captain 的 note + daemon 生成的 digest（顶层任务及徽标、
  未决 ask、48 小时内被回答的问题 = “决定”，先只存在 digest 里，wiki 以后接）到 `checkpoints` 表（迁移 0007），并写
  `~/.captain/snapshots/<workspace>-<hash>/checkpoints/<时间>.md` 和 `tasks.json`。rotate（默认开，只在 dock 模式）：
  Captain 当前这一轮结束后停掉旧会话，起**新会话**（不 resume），首条输入是 `capi captain prime` 的内容。之后再起 Captain 时，
  写过 rotate checkpoint 的那个会话不再被 resume。提醒：daemon 每分钟检查，距上次 checkpoint（或会话开始）超过
  `CAPTAIN_CHECKPOINT_EVERY_MIN`（120）或上下文超过 `CAPTAIN_CHECKPOINT_AT_CTX_PCT`（70）时，给 Captain 发一条 `[system]`
  提醒（每个会话每个 checkpoint 一次）；写不写由 Captain 决定。快照目前只有 tasks.json（PLAN / wiki 还不存在）。
- 窗口关着时 Captain 照常工作；需要人的事进 `asks`，可选用 macOS 通知提醒（参数化传参，不拼接 `osascript` 字符串，§22.5）。

**Leader**（设计稿里有，初稿漏了，review 指出后补上）

- 每个正在执行的顶层任务一个 `role='leader'` 的 run（`tasks.leader_run_id`）。它介于 Captain 和 worker
  之间：拆分和调整本父任务的子树、批准 worker 的 draft 子任务、先回答 worker 的问题，答不了才升级给用户。
- 任务详情里的 "Send to leader" / "routed via leader"、计划评论"回复给 owner（leader）"都由 `route_to` 实现。
- leader 是可选的：小任务（无子任务）不起 leader，worker 直接归 Captain 管。
- 实现（#101）：Scheduler 每一轮先处理 leader。顶层任务已批准、下面有已批准且没完成的子任务、还没有过 leader 时，起一个 `role='leader'` 的 run
  （模型取该任务的，brief = `task.brief` + 一段“你怎么当 leader”的说明），记到 `tasks.leader_run_id`。和 worker 一样每棵树最多自动起一次：
  崩溃的由恢复流程 `--resume`，正常结束的等人处理。树里子任务 intent 变化、worker 停下，攒成一条 `[captain]` 消息每轮发给 leader；
  子任务全部完成时提醒它验收后把顶层任务设为 verify；顶层任务 done/cancelled 时停掉 leader。leader 不能批准自己那棵树的计划（#99），
  不能改别的树（权限表 `subtree`）。

## 12. 策略层（机械检查）

旧系统的检查在 Claude hooks 里。新设计按"能不能在 agent 外部检查"分两类：

| 规则 | 放在哪 | 机制 |
|---|---|---|
| Captain 不写代码 | adapter 启动参数 | `--tools` 白名单 + Bash 允许规则（§11）；adapter 不支持则退化为 Stop 时检查 git diff 并报警 |
| 计划校验（无环、叶子有 brief/验收、模型合法） | core 命令 `plan.approve` | 校验不过拒绝事务 |
| 状态转移合法（如未 verify 不能 done） | core 命令 | 同上 |
| 代码通过 lint / 类型检查 / 单元测试才能验收 | `task.verify` | 先跑工作区的 `verify.commands`，失败则不进入 verifier（§4.10） |
| PR 自动挂到任务 | daemon 的 Stop 处理器 | 从 `turn_ended.lastMessage` 和本轮 `tool_call` 摘要里提取 PR URL → `artifacts` + `links` |
| 回复风格检查 | Stop 处理器 | 检查 `turn_ended.lastMessage`，不合格生成提醒（不阻断） |
| 权限请求 | PermissionRequest hook → daemon | 按策略自动允许/拒绝，或生成 ask 让人在 UI 里决定 |
| 危险命令事前拦截 | **仍需 agent 内部 hook** | PreToolUse 回调 `capi hook` 由 daemon 判断；外部只能事后发现。防误操作，不是安全边界（§22） |

结论：大部分规则能移出来，但"事前拦截"本质上移不出来。策略定义放在我们这里（`policies.ts`），
adapter 负责翻译成该 agent 的原生机制。策略只读 `AgentEvent`，所以换 adapter 不用改策略。

实现（回复风格检查）：`daemon/src/domains/policies/`（`replyStyle.ts` 是纯函数 `checkReplyStyle`，`service.ts` 订阅
`run.agent_event`）。只看 `turn_ended.lastMessage`，默认只查 Captain（人读的是它的回复），`roles` 可改。规则来自
config.json 的 `replyStyle`（zod 校验，`forbid` 里写错的正则在解析时就报错，只丢 `replyStyle` 这一段并记一条 warn，其余段照常生效（config.json 每段单独解析，哪段坏只丢哪段）），每轮重读，改了不用重启：

- `language`（默认不查，跟着人用的语言走；12/22 前默认 `zh`，英文对话里每次回复都会被提醒改中文）：去掉代码块、行内代码、URL、路径/id/文件名后，一个汉字约等于一个英文单词，
  汉字少于其他文字的单词数就算不合格（`en` 反过来）；合计不到 12 个的短回复不判。
- `maxChars`（默认 1200，`null` 关）：代码块以外的字符数。
- `forbid`（默认空）：`[{pattern, message}]`，JavaScript 正则（`u` 标志），在代码块以外的正文上匹配。
- `cooldownMin`（默认 10）：同一个 run 两次提醒至少隔这么久；冷却中的不合格只记日志。
- `enabled`：默认开；测试模式（`CAPTAIN_TEST=1`）默认关，免得别的黑盒用例多出提醒。

不合格时：日志 `reply style not followed`（规则、是否提醒）；有任务的 run 再记一条 task note。提醒不阻断、不建 Needs-you ask：
Captain 不单独收提醒，而是在人的下一条消息下面附一行 `[system] Reply style, …`（`captain/service/style_note.rs`，dock 不显示，
要它照常回答那条消息）。12/22 前是单独一轮、只许回 "ok"：人排队的问题和它落进同一轮时，Captain 只回 "ok"，问题就丢了。
其他角色走 `sendToRun`：以 `Reply style check on your last reply` 开头，逐条写哪条规则没守、上一条回复怎样，要它以后照做、
不要重发或改写那条回复；同时来了别的消息就回答那条，否则只回 "ok"。回应提醒的那一轮（`user_input` 里带这个开头）不检查，加上冷却，不会循环。协议和数据库都没改。

#194：检查对 Captain 生效时（`enabled` 且 `roles` 含 captain，`language` 不为 null），这个语言从 Captain 会话一开始就写进它的系统提示
（`RunPolicy.replyLanguage`），不再等第一次提醒才改口；已在跑或被 `--resume` 的会话沿用旧提示，下一个新会话生效。

```json
"replyStyle": { "enabled": true, "roles": ["captain"], "language": "zh", "maxChars": 1200,
                "forbid": [{ "pattern": "[\\u{1F300}-\\u{1FAFF}]", "message": "不要用 emoji。" }],
                "cooldownMin": 10 }
```

## 13. Scheduler

- 每当有 `task.*` 或 `run.exited` 事件，重算 `ready` 集合。
- 排序：叶子优先、wave 小的优先、关键路径上的优先（都由 core 从依赖图派生，§5.2）；在并发上限内派发。
- 派发 = 建 run → Supervisor spawn，brief 由 `capi task brief <task>` 生成（任务说明 + 验收 + 父任务上下文 + 相关 wiki）。
  实现（#99，协议 1.2.0）：`task.brief` 拼任务说明、验收、从顶层到它的路径、父任务 brief（截 1500 字）、它等的任务、兄弟任务、子任务；
  `run.start` 不传 brief 时就用它。wiki 等 M5。`plan.approve {id, expectVersion}` 是 M4 评审之前的最小版：草稿子树里每个叶子要有 brief 和验收、
  不能有死锁、父任务不能还是草稿，全部通过才在一个事务里改成 approved，否则 `validation` 带 `data.problems` 列出每一条。
  leader 只能批自己任务下面的草稿，自己那棵树的计划由用户（或 Captain 代为）批准。`task.block` 和 `task.move` 也拒绝和树边组成的死锁
  （父任务要等子任务都完成，所以子任务不能等“等着父任务”的任务）。
  多个拆法（#108，协议 1.10.0，Luke 12/16 定在 M3，只在 CLI/TUI 里选）：复杂工作 Captain 在草稿根下建 2–3 个“方案节点”
  （`capi task new … --parent <根> --option --brief "<一句话取舍>"`，`tasks.is_option`，永远是草稿，不能套在方案下面，也不能挂在已批准的任务下），
  每个方案下 3–7 个第一层子任务；更深的拆分等选定、批准后由 leader 展开。有没选的方案时 `plan.approve` 报 `unpicked_options`。
  `plan.pick {id, expectVersion}`（id 是方案）把它的子任务移到根下、原位置、原顺序，然后把所有方案节点（选中的已空）连同子树归档，
  去掉留下的任务和归档任务之间的依赖，记一条 `plan.picked {picked, kept, dropped}`；没选的方案在归档里还能看、能 unarchive。
  权限同 `plan.approve`：leader 不能替用户选自己那棵树的拆法。TUI：方案节点显示 🔀 和取舍，任务页 `p` 按两次选（批准走 Needs-you 的计划卡片）。
  人自己拆（#109，协议 1.15.0）：`plan.check {id, model?}` / `capi plan check`，TUI 任务页 `K`，Captain 也可调。起一个 headless 只读 reviewer
  （role 仍是 `verifier`，默认 verify 的模型），brief 里直接放整棵子树（标题、大小、模型、依赖、brief、验收）和上一层任务的说明，cwd 是树的 worktree /
  plain 目录，只读（`readOnlyCwd`，git 写命令拒绝），不问人。它按类别（`missing_work`、`dependency`、`granularity`、`unverifiable`、`parallel`、`unclear`）
  逐条 `capi plan finding <节点> --kind … [--field brief|acceptance|title --quote "<原文>"] --body …`（只能指向被检查的子树；引用必须在该字段里，
  否则拒绝，免得一出生就是孤儿评论），最后 `capi plan checked --summary …`。意见存成 #161 的评论（作者 = checker 的 run，label = 类别），
  结果记在被检查节点的历史里；一轮没 `checked` 就停的 checker 重跑一次。谁发起的谁收到结果（Captain / leader）；从不改树。
  跟进（协议 1.16.0，Mac mini 12/17：Haiku Captain 正文写“先后端再登录页”却没加依赖，批准后全部同时开工）：checker 的 brief 带上计划正文，
  新类别 `order` = 正文或 brief 写了先后、却没有依赖保证；Captain 每次 `plan submit` 后自动跑一次检查（`CAPTAIN_PLAN_CHECK_ON_SUBMIT=0` 关，
  测试模式默认关），结果回给 Captain，意见同时挂在节点上给人看。Captain 的角色提示和 task-sizing skill 写明“顺序只认依赖：写了先后就 `capi task block`”。
  M4 终验（12/17）：Captain 收到 6 条意见后只是列给人看、问“要我这样做吗？”，一条没改，根任务验收是空的，计划带着 5 条未处理的意见被批准。
  改为：检查的是 Captain 自己的草稿（树里的草稿不全是人建的、没有 leader）时，不管谁发起的（自动、Captain、人在 TUI 按 `K`），结果都发给 Captain，
  消息里写明这是它自己的草稿、人还没审：同意的意见直接改树（验收、brief、`capi task block`、拆分），回复写改了什么并 resolve；
  不同意或只能由人定的，回复理由、留着不关；最后几行告诉人改了什么、还剩什么。不再 `plan submit`（评审卡还在 Needs you 里，再提交会再触发检查）。
  人自己拆的树仍按原样：人发起的检查不发给 Captain，Captain 被请去检查时只总结给人、不改树。角色提示和 task-sizing skill 同步写明这些，并要求顶层任务也写验收（它的 verifier 只查这些）。
  草稿任务（自己或上面任何一层是草稿）只有人能直接 `run.start`；agent 和外部令牌一律拒绝，Captain 只能给顶层草稿启动 leader 写计划（12/22）。
  agent 限额（§10.4）改：Captain 的 actor 是固定的 `captain`，原来“一辈子最多建 8 个任务”会把 Captain 永久锁死，一套方案又要 10–20 个草稿；
  现在 Captain 建草稿不计数（人批准前什么都不跑），已批准任务按每小时计。worker / leader 不变。
  12/23 再改：人对这个 agent 说过话（给 Captain 发消息，或回答它的卡）就重新计数。上限防的是 agent 自己转圈，以前忙的一小时里连人的新要求也被拒，回了卡也没用。
- worker 完成后 `capi task verify` → 起一个 headless verifier run（便宜模型）检查验收，写 `verdicts`；FAIL 生成 `asks(kind='verify_fail')`。
  实现（#102，协议 1.3.0）：`task.verify {id, model?}` 先在任务的 worktree 里依次跑 `verify.commands`（每条默认 600 秒超时），
  有命令配置就记一条 `stage=commands` 的 verdict；失败就不起 verifier。通过后起 verifier（默认 haiku，`CAPTAIN_VERIFIER_MODEL`），
  只读策略（Read/Grep/Glob，Bash 只放行 `capi` 和只读 git，dontAsk 拒绝其余），brief 里有任务 brief、看改动用的 `git diff <baseSha>`、
  worker 的 evidence，让它跑一次 `capi verdict record --result --passed --total --summary`（只有 verifier 自己的 run 能记，每次验收只记一条）。
  PASS：任务从 verify 改成 done，停掉 worker 和 verifier。PARTIAL/FAIL：`verify_fail` ask（有活 leader 就给 leader，否则给人，带分数），
  任务回到 todo，消息发给 worker 让它修完再交。verifier 结束了还没记 verdict → `stuck` ask。
  12/22：summary 固定格式：一句话结论，每条标准一行 `- [pass|fail|unchecked]`，证据放 `Details:` 后。查不了的标准记 unchecked（结果 partial，不催 worker 改）；
  能证明改动前就有的失败不算这次的。人可以在卡片上回答 `Accept as is`（ask 的 options）：记一条人接受的 PASS 并完成任务（#578），agent 说这句不算。
  agent（`run:` 发起）把任务设成 verify 时自动验收（`CAPTAIN_AUTO_VERIFY`，测试模式默认关）；人设 verify 不自动，可能要自己判。
  12/16 真机验收后改：verifier 不再用 dontAsk（它连沙箱里的命令也拒，Haiku 被拒就不记结论退出）。现在 Bash 在沙箱里不问就跑、不许出沙箱重试
  （`sandboxEscape: false`），没有编辑工具；"不改代码"由 daemon 机械检查：开始前和结论后比对 worktree 的 HEAD + `git status --porcelain`，
  变了结论作废并发 `stuck`。一组 verifier 都没给结论时自动重来一次，第二次还没有才 `stuck`。顶层任务 PASS 也自动 done（Luke 12/16 定）。
  验收中有人改了任务的完成条件或 brief（探索 V2，12/22）：停掉正在验收的 verifier，它的结论不算，按新内容重新验收一次；
  还在跑 verify 命令时改的，命令跑完后 verifier 直接拿新内容。同时改了状态的，按状态走，不自动重验。
  验收中人对 worker 说话（在终端里打字或发消息，Luke 12/24）：验收照常进行，状态不变；结论等 worker 答完这一轮才生效。prompt hook 会告诉 worker：
  是提问就只回答；要加活就先自己把任务设回 todo（验收随之作废），做完再交。worker 没说就改了代码的，结论不算，退回 worker 重新交。
  verify 命令运行期间有新提交，就在新提交上重跑命令。
  brief 要求 verifier 用最小的命令判断、每条只跑一次；不在旧提交的副本上跑整套测试；环境里缺东西（凭据、Docker、网络、被别的 run 占用的容器）造成的失败
  记 `[unchecked]`，不算任务失败；不停、不删不是自己启动的容器和进程（Luke 12/24）。
  daemon 从命令前后的 hook 记下 worker 和 verifier 跑过的检查（测试、lint、构建）：命令、提交、有没有未提交的改动、结果、耗时、输出结尾，存 `checks-seen.json`。
  命令前后和开始验收时文件内容都一致才算（先测后提交也算），写进 brief 和任务历史，verifier 不再重跑；管道或 `;` 盖住退出码的，由它自己读输出。worker 口头说的不算证据。
  只认在本任务工作树里跑的：命令里 `cd` 到或写到别处的路径、路径里有变量、开头是 `!` 的，都不记（跑通的可能是别的代码），verifier 自己跑。
  一条命令里先改文件再跑检查（agent 常这样写）也记，按命令结束时的文件算；检查之后只提交、只看结果的照记，又写了文件的（比如 `git stash pop`）不记，失败的也不记（可能是改文件那步失败）。
  别的任务在完全相同的文件上跑过的也算：父任务收下最后一个子任务后，文件往往和子任务测过的一样。
  verifier 12 分钟没有得到任何新结果（反复跑同一条命令、结果一样，或者什么都不做）就停掉，自动重来一次，再不行发卡片。正在跑的命令不算停滞，跑满 1 小时才算。
  检查丢了（任务在等检查，却没有检查在跑，或 verifier 的进程没了而没人知道）：watchdog 看到两次就自动重新开始，每次交接只补一次，之后发卡片。worker 的终端被人接管不影响这一条。
  检查被撤掉时（任务状态变了、归档了），daemon 自己正在跑的验证命令也一起停，连同它们启动的子进程；以前会在后台跑完。
  第二轮真机验收后：verifier 回到 dontAsk（不问人），沙箱里的普通命令照跑；带 `$VAR`、`$?`、`$(…)`、循环的命令 Claude 不按沙箱放行，会被拒，brief 里写明不要用。
  leader 去掉沙箱自动放行（`sandboxAutoAllow: false`）：只有 allow 列表里的命令能跑（之前 dontAsk + 沙箱放行让 `capi … | python3` 也能跑）。
  子任务全部 done 且自动验收开着时，daemon 自己把顶层任务设成 verify 并起 verifier，leader 只收到通知（Haiku leader 曾因一条命令被拒，以为设不了 verify，树卡了 13 分钟）。
  中间层任务（有子任务、也有父任务）永远不是 ready 的叶子，没有 worker 会接：它自己的子任务全部 done 后，daemon 同样把它设成 verify 并起 verifier，PASS 后它合进父分支（blackbox m3/journey 发现三层树卡在中间层）。
  leader 要人拍板时常只写在自己终端里（#173）：leader 一轮结束时最后一段是问句或请求决定、且它没有给人的未决 ask，daemon 把这段话作为 question ask 发到 Needs you（author 为该 leader，回答照常转回 leader）。
  12/22：leader 自己提交的 plan_review 不算“给人的未决 ask”（之前它让这张网失效：计划在等批准，问题只留在终端里）。正在写计划的 leader 先收到一次提醒：
  能自己定的自己定，只有人能答的每个问题一张卡、带选项；它下一轮既没建卡也没回 `settled`，才把原话发成 ask。人不回答就关掉 leader 的问题卡时，leader 会收到“自己定，别再问”。worker 卡在 Captain 自己 worktree 的信任对话框（其他在跑的 Claude 写回旧的 ~/.claude.json 冲掉了信任条目），daemon 停掉它、重写信任、用同样的请求重新启动，最多 3 次，之后才问人。
  Luke 12/16 改为黑名单：worker、verifier、leader 的 Bash 都默认放行（allow 规则 `Bash`），只拒 `DANGEROUS_BASH`（`runs/policy.ts`：force push、
  删远端分支、推 main/master、`--no-verify`、`gh pr merge`、sudo、管道给 `sh`/`bash`、`security`（钥匙串，Seatbelt 不关）、`launchctl`、`capi daemon` 等）。
  三者都不许出沙箱重试（`sandboxEscape: false`）：宽的 `Bash` allow 会把沙箱外重试也自动批掉，沙箱就不是边界了。沙箱拦下的命令直接失败，
  worker 真需要时自己 `capi ask create`（Luke 选的）。leader 的"不写代码"改由沙箱保证：`readOnlyCwd` 把它的 worktree 放进 denyWrite、
  加 `Edit(//<cwd>/**)` deny、git 公共目录显式放进 denyWrite（第四轮真机：只不放进 allowWrite 不够，Claude 沙箱自己会放开它，leader 的 `git commit`/`checkout -b` 成功了），
  另外 deny 改 ref/index 的 git 子命令（commit、checkout、branch、reset、merge、update-ref…），仍无 Edit/Write 工具，dontAsk。verifier 的 worktree 仍可写（测试会写缓存和构建产物），靠 daemon 前后比对。verifier 的 Edit/Write/NotebookEdit 也 deny：沙箱只管 Bash，auto 下 Write 能不弹卡写到 worktree 外（v2 12/22 真机发现）。
  worker 原来的 git 白名单（`workerGitPolicy`）随之删掉。
  Luke 12/16 23:39 改回"别直接失败，问我"：worker 可以出沙箱重试（`sandboxEscape: true`），PreToolUse hook 把带 `dangerouslyDisableSandbox`
  的 Bash 转成 `ask`，于是走 Claude 自己的权限流程，由 PermissionRequest hook 进 Needs you，只问一次。PreToolUse 直接给 allow 跳不过
  Claude 对出沙箱的检查，第二轮真机上要批两次。leader、verifier 仍不出沙箱。worker 和 verifier 禁止 `git worktree`、`git switch`、
  `git checkout -b/-B/--orphan`：Luke 的全局 CLAUDE.md 允许 agent 读，里面"改动先开 worktree"那条曾让 worker 提交到自建分支上。
  沙箱拦下的网络请求（不在 allowedDomains 里的 host）不走 PermissionRequest：Claude 在本轮结束约 6 秒后只发一个 Notification
  （`permission_prompt`，"A sandboxed command needs network access"），在自己的终端里等人按 ctrl+x o/y。适配器把它翻成
  `blocked{kind:'network'}`（协议 1.9.0），host 取自前一次失败调用的 `deny network-outbound <host>`。daemon 据此开一条 Needs you 询问，
  写明 host 和去终端里按什么键。Captain 自己批不了：没有 hook 能回答这个提示。agent 继续往下做后，这条询问自动关闭。
  worker 的沙箱放开 Luke 的 SSH agent socket（`SSH_AUTH_SOCK`，Luke 12/17 选的）：ssh remote 上的 fetch/push 不用每次出沙箱批准，
  解冲突时也一样。钥匙文件仍被 Claude 沙箱藏着，agent 只负责签名，网络也仍只限 allowedDomains。leader、verifier、Captain 不给。
  Rust daemon（12/21，Luke："全部打开吧，什么都没有不好用"）：每个角色默认都带上用户自己的 skills、插件、`~/.claude/settings.json`、
  MCP server 和 claude.ai 连接器，跟平时用的 Claude Code 一样（不再加 `--strict-mcp-config` / `--setting-sources project,local`）。
  固定工具表的角色（Captain、leader、verifier、plan check）多 `Skill` 和 `ToolSearch`（少了 ToolSearch，183 个 MCP 工具的
  schema 全塞进 prompt，一轮约 17.5 万 token）。dontAsk 角色看得见用户的 MCP 工具却一调就被拒，allow 规则 `mcp__*` 不生效
  （Claude 2.1.353 实测），只能逐个 server 写，所以给它们加一个 matcher `^mcp__` 的 PreToolUse hook
  （`capi hook PreToolUse --user-mcp <本 run 自己的 server>`）：名字读起来是查询（get/list/search/read…，且不带 create/send/
  update/delete 等写词）的放行；其余一律拒绝，并告诉 agent 交给 worker 任务或请人来做。这些角色没人盯着、也不会问人，邮件
  发出去收不回，所以分不清的按写处理。本 run 自己的 server（Captain 的连接器代理）不归这个 hook 管，照旧由 daemon 代理拦未批准的工具。
  worker 用 auto mode，由分类器判断读写，不加 hook。代价：用户自己的 hooks（Luke 的 peon.sh 提示音等）也会在每个 agent 里跑。
  trial 变体只带 skills，不带用户 MCP / 连接器（它不碰外部世界，§21.2）。关回去：`agents.userMcp: false`、`agents.loadUserSettings: false`。
  以前（TS daemon 和 12/21 前的 Rust daemon）除 Captain 外都关掉 claude.ai 连接器：leader 曾带着 158 个 Gmail/Drive/Notion 工具定义（约 16 万 token）启动。
- 任务变成 done 或 cancelled（不管谁改的）时，daemon 停掉它还活着的 worker（`domains/scheduler/finished.ts`），会话留在盘上可以续跑。
  daemon 重启后 leader 由续跑的 run 接着做：leader pass 沿 `resumedFrom` 找到最新的那个，并更新 `leader_run_id`（12/16 真机验收发现的 bug）。
- daemon 处于 `draining`（§7.6）时不派发。可在配置里整体关掉（手动模式），M1 就是手动模式。
  实现（#100）：只派**子任务**（建成 approved 的顶层任务是 Luke 手动点 Run 的卡片），外加批准过计划、没有子任务的顶层任务（`^b c` 建的一步草稿，y y 批准就是“去跑”，Mac mini 12/17 批准后没人跑）；每个任务最多自动派一次（之前有过 worker run 的，不管失败还是结束了没标 done，都等人或 leader 处理），
  所以失败不会循环重试，daemon 重启也不会重复派。ready 现在也看祖先的 blocker 和祖先是否 cancelled，和批次一致。
  并发上限只算忙的 worker（queued/starting/working/waiting_permission），idle 的不占位：做完的 worker 会一直 idle，算进去队列就永远卡住。
  事件后等 3 秒（`CAPTAIN_SCHEDULER_SETTLE_MS`）没有新的任务事件才派，免得 Captain 一条条建树时第一个叶子先跑。启动失败的任务生成一条 `stuck` ask，
  任务被改过之前不再重试。配置：`CAPTAIN_SCHEDULER=0` 手动模式，`CAPTAIN_MAX_WORKERS`（默认 3）；测试模式默认关。
- 限额：agent 发起的 spawn 每分钟上限、树最大深度、单 agent 建子任务数上限（§10.4）。

## 14. 外部事件：通用轮询与事件订阅

任务要能感知外部世界的变化：PR 状态、文档状态、某个接口返回的状态、某条命令的输出……三个原则（Luke 12/14）：

1. **轮询，不用 webhook**：个人机器没有公网入口，轮询简单可靠，也和他在公司用的 PR Watcher 一样。
2. **通用机制**：GitHub PR 只是一种数据源。间隔、快照、比较、去重、合并、订阅匹配、动作都在通用层，
   新增一种数据源只需要实现"怎么取"和（可选的）"怎么比"。
3. **路由是确定性的代码，LLM 不在路径上**：不把事件发给 Captain 再让它转给谁。任务**声明**订阅什么、收到后做什么，
   daemon 用代码匹配并直接执行。LLM 只出现在终点（被唤醒的那个 agent），Captain 只是可选的订阅者之一。

### 14.1 流程与分层

```
            ┌──────────── 数据源（可插拔）────────────┐
            │ github-pr  http-json  command  file  …  │  只负责：取一次快照（items）
            └───────────────────┬────────────────────┘
通用层：  调度（间隔/抖动/超时/退避）→ 与上次快照比较 → 类型化变化 → 去重 → 写入 events 表
                                                                        │
          ┌─────────────────────────────────────────────────────────────┤
          ▼                                                             ▼
   订阅匹配（纯函数）→ 合并 / 限速 / 风暴保护 → 动作（纯代码）     Dashboard widget 读最新快照（§18）
```

同一个数据源实例既可以驱动事件订阅，也可以喂 Dashboard 的 widget，定义只写一次。

### 14.2 数据源接口

```ts
export interface SourceKind<Cfg, Item> {
  kind: string;                                   // v1：'github-pr' | 'http-json' | 'command'
  config: z.ZodType<Cfg>;                         // 实例配置的 schema
  poll(cfg: Cfg, ctx: PollContext): Promise<Item[]>;   // 取一次完整快照；ctx 带密钥解析、超时信号、上次的 ETag
  key(item: Item): string;                        // 条目身份，如 'owner/repo#12'、文档 id
  version?(item: Item): string;                   // 可选快速路径：版本没变就不做细比较
  diff?(prev: Item | undefined, next: Item | undefined): Change[];   // 可选：专用比较，产出领域事件
  changeKinds: Record<string, z.ZodTypeAny>;      // 事件类型 → data 的 schema；订阅校验、CLI 补全、Change.data 校验共用
}

export interface Change {
  kind: string;               // 'pr.ci_failed'、'item.changed' …
  observationKey: string;     // 去重用：'ci_failed@<sha>'、'status=approved@<version>'
  summary: string;            // 一句话，模板化消息用
  data: unknown;              // 结构化细节，按 changeKinds[kind] 校验
}
```

`SourceKind` 只描述**快照型**数据源：每次取完整列表，和上次比较。日志这种流式数据是另一个接口
`StreamSource { open(cfg, ctx): AsyncIterable<Line> }`，只给 Dashboard，不产出订阅事件，不混进快照比较。

**没有专用 `diff` 的源用通用比较**：实例配置里声明要盯哪些字段，通用层产出
`item.added`、`item.removed`、`item.changed`（带 `field`、`from`、`to`）。例如盯一个文档列表的 `status` 和 `version`：

```json
{ "id": "design-docs", "kind": "http-json", "intervalSec": 600,
  "config": { "url": "https://wiki.example.com/api/pages?label=design",
              "headers": { "Authorization": "Bearer {{secret:wiki_token}}" },
              "items": "$.results[*]", "key": "$.id",
              "fields": { "title": "$.title", "status": "$.status", "version": "$.version.number" } },
  "watch": ["status", "version"] }
```

**v1 内置的数据源类型**

| kind | 取什么 | 比较 |
|---|---|---|
| `github-pr` | 一条 GraphQL 查询拿到所有被订阅的 PR + 我开的 PR（state、head sha、mergeable、review decision、checks 汇总、最新评论 id），用本机 `gh` 的登录 | 专用：`pr.opened/ci_failed/ci_passed/changes_requested/approved/commented/conflict/merged/closed`，并记录每个 head sha 供 PR 版本对比（§19.2） |
| `http-json` | 请求 URL，用 JSONPath 取出条目和字段 | 通用字段比较；可选阈值（数值字段越过阈值时产出 `item.threshold`） |
| `command` | 执行一条命令，输出 JSON 数组 | 通用字段比较 |

下面这些**不是** `SourceKind`：
- Prometheus：`http-json` 的预设（PromQL 走 `/api/v1/query`），不单写一个 kind。
- `log-tail`：流式 `StreamSource`，只给 Dashboard 的日志 widget（§18）。
- Captain 自己的数据（成本、进度）：Dashboard 的 `captain` widget 直接调 core 查询，不绕数据源。
- `file`：不做，需要时用 `command`。

**以后的预设**：Google Docs、Confluence、Linear、Jira 等不写专门代码，而是在 `http-json` / `command` 之上提供预设
（填好 URL、JSONPath、字段和事件名，比如把 `item.changed{field:status}` 映射成 `doc.status_changed`）。真要专用比较时
再实现 `diff`。

### 14.3 数据源实例与快照

```sql
CREATE TABLE sources (
  id TEXT PRIMARY KEY,             -- 'gh-mine'、'design-docs'
  kind TEXT NOT NULL,
  config TEXT NOT NULL,            -- JSON，引用密钥只写 {{secret:name}}（§18.3）
  watch TEXT,                      -- 通用比较要盯的字段
  interval_sec INTEGER NOT NULL,   -- 默认 300，最小 60
  enabled INTEGER NOT NULL DEFAULT 1,
  approved INTEGER NOT NULL,       -- command 源、新主机需要 Luke 批准（§18.4）
  state TEXT NOT NULL DEFAULT 'ok',-- 'ok' | 'error' | 'backoff'
  last_error TEXT
);
CREATE TABLE watch_state (         -- 每个条目的上次快照
  source_id TEXT NOT NULL REFERENCES sources(id), item_key TEXT NOT NULL,
  snapshot TEXT NOT NULL, version TEXT, seen_keys TEXT NOT NULL,   -- 已发过的 observationKey
  polled_at TEXT NOT NULL,
  PRIMARY KEY (source_id, item_key)
);
```

数据源也可以写在 `~/.captain/dashboard/sources.json` 里（和 Dashboard 共用一份定义），daemon 加载时同步进 `sources` 表。

**通用层负责的事**（每种数据源都自动获得）：
- 调度：按 `interval_sec`，加 10% 抖动；单次超时；失败指数退避，进入 `error` 时只发一条 ask，不刷屏。
- 只在有订阅或有 widget 用到时才轮询；没人用的源自动暂停。
- 去重：同一个 `observationKey` 永远只发一次。比如同一个 sha 上 CI 重跑又失败只算一次；
  失败后通过、再失败，是新的事（key 加 `#2`），会再发。
- 首次是基线：新加的源或订阅，第一轮只记快照，不发事件。
  已有的源后来多跟一个 PR：上次轮询之前写的评论和 review 只记不发，当前状态（CI、冲突）照发。
- 离线回来只看净变化：中间状态不逐条重放。
- 事件 actor 是 `source:<id>`，写进 events 表，`capi events tail --type 'pr.*'` 可查。

### 14.4 订阅：任务声明，代码执行

订阅是**任务定义的一部分**（和 brief、验收标准一样），可以在计划里写好，Approve 时随任务一起生效；也可以运行中用 CLI 加。

```sql
CREATE TABLE subscriptions (
  id TEXT PRIMARY KEY,
  task_id TEXT REFERENCES tasks(id),            -- NULL = 全局订阅
  source_id TEXT REFERENCES sources(id),        -- NULL = 任意源
  match TEXT NOT NULL,                          -- JSON 谓词，见下
  actions TEXT NOT NULL,                        -- JSON 数组，按顺序执行
  created_by TEXT NOT NULL,
  until TEXT NOT NULL DEFAULT 'task_closed',    -- 'task_closed' | ISO 时间 | 'forever'
  paused INTEGER NOT NULL DEFAULT 0
);
```

**匹配条件**是结构化的 JSON 谓词，不是自然语言，也不是脚本。只支持 `eq`、`in`、`glob`、`exists` 和 `all`/`any` 组合：

```json
{ "kind": { "in": ["pr.ci_failed", "pr.changes_requested"] }, "data.repo": { "eq": "owner/repo" }, "data.number": { "eq": 12 } }
{ "kind": { "eq": "item.changed" }, "data.field": { "eq": "status" }, "data.to": { "in": ["approved", "rejected"] } }
```

**动作**是固定的几种，全部由代码执行：

| 动作 | 做什么 | 有没有 LLM |
|---|---|---|
| `set_task` | 改任务状态，比如 `pr.merged` → intent 改为 `verify`；`pr.closed` 未合并 → `blocked` | 无 |
| `ask_user` | 在 Needs you 里生成一条带链接的 ask | 无 |
| `notify` | 只在任务卡片上显示徽标 | 无 |
| `wake_leader` | **v1 默认**：把模板化的消息投递给该任务的 leader（任务自己的 leader，没有就沿祖先链找最近的 leader）；leader 已退出就恢复会话再投；整条链上都没有 leader 或恢复失败 → 降级为 `ask_user` | 终点 leader 处理 |
| `wake_run` | 投递给产出该 PR / 负责该任务的那个 run；run 已退出就恢复会话再投，恢复不了则 handler 转给 leader | 终点 agent 处理 |
| `spawn_run` | 用模板 brief 为该任务起一个新 run（如"CI 失败，修复它"），带上事件内容 | 终点 agent 处理 |
| `notify_captain` | 作为 `origin='watcher'` 的输入给 Captain | Captain 是订阅者之一，不是中转 |

**默认订阅**（可在配置里改）：
- PR 挂到任务上时（§12），自动为该任务加：
  - `ci_failed`、`changes_requested`、`conflict`、`commented` → `wake_run`（产出这个 PR 的子任务 agent，**负责处理**）
    + `wake_leader`（**知会**）；但评论和 review 的作者不可信时（§22.4），改为 `ask_user`，不自动唤醒；
  - `merged` → `set_task(verify)` + `wake_leader`；`closed` 未合并 → `set_task(blocked)` + `ask_user`。
- **两边都收到（Luke 12/14 定）**：订阅挂在任务上，事件同时发给产出 PR 的子任务 agent 和负责的 leader。子任务 agent 最了解
  这段代码，leader 知道整棵子树的上下文。

**两边同时收到时谁动手**（规则在代码里，不靠两个 LLM 协商）：
- 每个投递出去的事件带一个 `handler` 字段，由代码决定：默认是子任务的 run。发给子任务的消息写"由你处理"，发给 leader 的
  消息写"知会：r_42 正在处理，除非需要介入否则不用动作"。
- **分支租约**：每个任务分支同一时间只有一个持有者（默认是该子任务的 run）。worktree 里装一个 `pre-push` hook，通过 `capi`
  校验租约，不是持有者的 push 会被拒。这是**协作约定**，挡的是两个正常工作的 agent 撞车；agent 用 `--no-verify` 或删 hook
  就能绕过（§22.5）。
- **leader 接手**：leader 认为需要介入时（比如修复要跨多个子任务、或者应该改计划），执行 `capi events claim <event-id>`：
  租约转给 leader 指定的 run，原 handler 收到"已由 leader 接手，停止处理这个事件"的消息。这是显式的、会被记录的动作。
- **自动升级**：handler 在规定时间内（默认 30 分钟）没有新的提交或回应，或者它的 run 已退出且恢复失败，事件自动升级：
  handler 改为 leader，leader 收到"需要你处理"的消息。
- 没有子任务 run（比如 PR 是 leader 自己开的）时，handler 直接是 leader。
- 全局：我开的、没挂在任务上的 PR，`ci_failed`/`changes_requested`/`approved` → `ask_user`。这是 Luke 现在 PR Watcher 的
  等价物，只是落到 Needs you，而不是靠 Captain 转述。

### 14.5 合并、限速、防风暴

- **合并窗口**：投给同一个 leader（或 run）的事件先缓冲 60 秒（配置），合成一条消息，例如"PR #12：CI 失败（2 个 job），新增 3 条评论"。
  `set_task`、`ask_user`、`notify` 不等窗口，立即执行（它们是幂等的）。
- **限速**：同一个 leader（或 run）每 5 分钟最多被唤醒一次，期间的事件继续合并。
- **风暴保护**：单轮同一个源产生超过 N 个事件（默认 10），对 LLM 的动作改为一条摘要 ask，不逐条唤醒。

### 14.6 外部文本是不可信输入

PR 评论、CI 日志、文档内容、接口返回都是外部写的，唤醒 agent 时等于把外部文本塞进它的上下文（§10.5）。规则（§22.4）：
只有可信来源的事件才会自动唤醒 agent，其余走 `ask_user`；投递的消息由模板生成，只带摘要和链接，`spawn_run` 的 brief 不放外部正文；
需要带外部文本时放进围栏并标注来源。围栏和提示是软缓解，不是防护。agent 需要全文时用
`capi source item <source> <key> --json` 自己读，结果同样带来源标注。

### 14.7 CLI

```
capi source add --kind http-json --id design-docs --config-file docs-source.json --interval 600
capi source test design-docs            # 干跑一轮：取到哪些条目、和当前快照比会产出哪些事件（不写库）
capi source list / pause / remove
capi source item gh-mine owner/repo#12 --json
capi source pr owner/repo#12 --json          # 这个 PR 上次轮询时的状态（合并/草稿/CI/review）和距今多久；没源在跟就 found:false
capi watch add --task t_9c1d --source gh-mine --match-file m.json --do wake_run
capi watch test --event '{"kind":"pr.ci_failed","data":{...}}'   # 会命中哪些订阅、执行哪些动作
capi watch list --task t_9c1d --json
```

`source test` 和 `watch test` 让人和 agent 都能在事件真正发生前确认取数和路由都对。

### 14.8 代码位置与里程碑

- `daemon/src/sources/`：`registry.ts`（kind → 实现）、`scheduler.ts`（调度、退避、按需暂停）、`snapshot.ts`（快照、通用比较、
  去重、基线）、`kinds/`（`githubPr.ts`、`httpJson.ts`、`command.ts`）、`presets/`（Prometheus 等）、`streams/logTail.ts`。
- `daemon/src/subscriptions/`：`match.ts`（谓词求值，纯函数）、`actions.ts`、`coalesce.ts`。
- Dashboard（§18）不再有自己的数据源实现，直接读 `sources/` 的最新快照。
- **M2 末尾**：通用层 + `github-pr` + 全局订阅（`ask_user`），直接替代现在的 PR Watcher。
- **M3**：任务级订阅，`wake_run` + `wake_leader`（默认两边都发）、handler 与分支租约、`capi events claim`、自动升级，`spawn_run` / `set_task`，和 leader、PR 自动挂接一起；`http-json`、`command`。
- **以后**：文档类预设。

**实现说明（M2 line F，#28）**：
- 代码在 `daemon/src/domains/sources/`（`kinds/githubPr.ts`、`scheduler.ts`、`service.ts`、`defaults.ts`）和
  `daemon/src/domains/subscriptions/`（`match.ts`、`coalesce.ts`、`service.ts`）；表在 core 迁移 0005（`sources`、`watch_state`、
  `subscriptions`）。方法：`source.add/list/set/remove/poll/item`、`watch.add/list/remove/test`（协议里叫 Watch，避免和传输层的
  Subscription 重名）。`capi source test` 用 `capi source poll --dry-run` 代替。
- github-pr 一次 GraphQL（`gh api graphql --input -`）：viewer 的开放 PR + 配置里的 PR + 之前见过且仍开放的 PR（合并后还能报
  `pr.merged`）。变化 key：`ci_failed@sha`、`commented` 按评论 id、`approved`/`changes_requested` 按 review id。摘要只用模板，
  不带标题和评论正文；评论正文只在给人的 ask 里出现，放在围栏里。`data.self` 标记 gh 用户自己（及用同一登录的 agent）的评论。
- 部分失败：GitHub 对某个 PR 报错时，`gh` 退出码是 1，但其余数据照样在 stdout 里，要照常处理。`NOT_FOUND`（仓库或 PR 没了）
  就不再跟；其他错误（SSO 过期、超时）保留它上次的快照和已发过的 key，恢复后不重报。只有什么都没拿到时，这次轮询才算失败。
- 首次启动自动加 `gh-mine` + 全局订阅（`ci_failed`、`changes_requested`、`approved`、`commented`（非 self）、`conflict` →
  `ask_user`），`~/.captain/sources.seeded` 记录已做过，删掉的不会再加回来；`CAPTAIN_GITHUB_WATCH=0` 关闭。只有默认的 `~/.captain` 默认开：gh 登录是整台机器的（钥匙串），测试用的 CAPTAIN_HOME 会把真人的 PR 列进 Needs you（#182），所以其他 home 要 `CAPTAIN_GITHUB_WATCH=1` 才开。比上面列的多了评论和冲突，
  因为旧 PR Watcher 也报这些。
  12/25 起（Luke）：这条默认订阅只为 Quoll 自己任务的 PR 出卡片；同一 GitHub 账号下别的 PR 不出，除非人自己建了订阅（`capi watch add`）
  或在 source 的 `prs` 里点了名（`subscriptions/service/foreign.rs`）。**启用后要关掉旧的 PR Watcher**，否则同一件事会报两遍。
- 任务级订阅从 M3 提前到 M2（协调者要求），但只有 `wake_run` + `wake_leader` + handler 规则；租约、`capi events claim`、
  自动升级仍是 M3。没有 handler run 时 leader 成为 handler；连 leader 都没有时转 `ask_user`。合并窗口和限速：
  `CAPTAIN_COALESCE_S`（60）、`CAPTAIN_WAKE_MIN_INTERVAL_S`（300）。投递时 run 已结束 → 转成 ask（M3 再做 resume）。
- 连续 3 次轮询失败 → `error`，只发一条 ask；之后按指数退避（最长 1 小时）继续重试。手动 `capi source poll` 的失败直接报错，不计数。
- agent 只能订阅自己的任务（worker 本任务、leader 子树），不能建全局订阅。
- 重启不丢消息（Rust，`subscriptions/outbox.rs`）：等着投递的消息和「事件处理到第几条」存在 `$CAPTAIN_HOME/source-news.json`。
  启动时补处理已记录但没路由的变化，再投递没发出去的消息，发出后删掉。run 正在排队、启动中或被人接管时，消息留在这里等，不进 run 的内存队列。

**实现说明（M3 #105 第一部分，`subscriptions/prLinks.ts`）**：
- PR 自动挂接：github-pr 的变化带上 `headRef`；head 分支是 `captain/<task>` 的 PR 自动挂到该任务；agent 自己开的 PR
  （`gh pr create` 或 GitHub MCP 的 `create_pull_request` 成功，输出里正好一个 PR 链接）挂到这个 run 的任务。
  只在消息里提到的 PR 不算：它关闭或合并和这个任务无关（Rust，v0.3.2 之后；以前会挂上）。挂接 = 给任务加一条订阅（`itemKey` 等于这个 PR，`ci_failed/changes_requested/conflict/commented`
  → `wake_run` + `wake_leader`）+ 在任务历史记一条 note（TUI 的 Links 从这里读到）。不加新表：挂没挂看任务有没有这条订阅。
- 挂在任务上的 PR，全局的"我的 PR"订阅不再给人发同一件事（任务自己处理）。
- `pr.merged` → 任务改成 verify；`pr.closed`（未合并）→ blocked + 给人一条 ask。由代码执行，没用 `set_task` 动作（不改协议）。
- handler 的 worker 已经退出（任务没完成）：用 `--resume` 续它的会话，把消息作为第一条输入；同一个旧 run 只续一次，之后的消息发给续出来的那个。
- 自动升级：被 `wake_run` 叫去处理的 run，`CAPTAIN_ESCALATE_S`（默认 1800）内没有动静（任务上没有新 commit，它或它续出来的 run
  也没在任务上写任何东西；单纯回一轮不算，每条投递都会产生一轮），就交给最近的 leader（"you are handling it now"）；没有 leader
  就给人一条 ask。只记在内存里，daemon 重启后未到期的不再升级。没做租约和 `capi events claim`：现在每个任务只能有一个 worker，
  不会两个 agent 抢同一件事。
- daemon 推送集成分支并开 PR 在第二部分。

### 14.9 限制

- 延迟最长一个轮询间隔，这是选轮询的代价，Luke 已接受。
- 确定性只管到"谁在什么时候收到什么"为止，`wake_run` 之后 agent 怎么处理仍然取决于模型。
- 通用字段比较只能发现"值变了"，语义判断（"这次文档修改重要吗"）不在这一层做；需要的话订阅一个 `spawn_run`，让 agent 去判断。

## 15. 配置

`~/.captain/config.json`（zod 校验，报错具体到字段；daemon 监听文件变化热加载非结构性字段）。整个文件不是合法 JSON，或
`agents` 这段读不出来时，写日志，`capi doctor` 报错（只查 JSON 语法），`agents.permissionMode` 按更严的 `acceptEdits` 算：
写错一个逗号不能让 agent 拿到比原来更宽的权限。

```json
{
  "workspace": "~/repos/my-project",
  "claude": { "bin": "/opt/homebrew/bin/claude", "defaultModel": "opus", "defaultEffort": "high" },
  "scheduler": { "enabled": false, "maxWorkers": 3, "maxSpawnsPerMin": 6, "maxDepth": 5 },
  "reaper": { "stuckAfterMin": 15 },
  "captain": { "checkpointEveryMin": 120, "checkpointAtCtxPct": 70 },
  "terminal": { "scrollbackLines": 5000, "keyframeEveryMin": 5 },
  "upgrade": { "drainTimeoutMin": 30 },
  "snapshot": { "dir": "~/.captain/snapshots/<workspace>", "autoCommit": false },
  "verify": { "commands": ["pnpm lint", "pnpm typecheck", "pnpm test:unit"] },
  "sources": { "defaultIntervalSec": 300, "minIntervalSec": 60, "jitterPct": 10 },
  "subscriptions": { "coalesceSec": 60, "wakeMinIntervalMin": 5, "stormThreshold": 10 },
  "replyStyle": { "enabled": true, "roles": ["captain"], "language": "zh", "maxChars": 1200, "cooldownMin": 10 }
}
```

### 15.1 一个 workspace 多个仓库（12/16，Luke 同意）

Luke 的 workspace（`~/repos`）是一个装着多个仓库的目录，本身不是仓库，worker 建不了 worktree。改为：

- `workspace`（`CAPTAIN_WORKSPACE`）可以是一个仓库，也可以是装多个仓库的目录。
- 顶层任务带 `repo`（协议 1.4.0，`capi task new … --repo <名字或绝对路径>`）：名字按 workspace 下的子目录解析。
  不写时就用 workspace 本身（旧行为）。裸仓库也可以（worktree 从裸仓库建；Mac mini 的 `~/repos/captain-ide` 就是裸仓库）。
- 子任务没有自己的 repo（`null`），用所在树顶层任务的。给子任务传 repo 会被拒。
- 树里只要有一个 worktree，repo 就不能再改，也不能把子树移到另一个仓库的树下：分支都在原仓库里。
  `worktrees.repo` 记下实际用的仓库，之后的合并、清理都按它来。删除时的分支清理项写成 `<repo>::<branch>`。
- 建任务和改 repo 时，daemon 当场检查路径是不是 git 仓库；workspace 不是仓库、任务又没给 repo 时，报错里会提示加 `--repo`。
  12/17 起这个检查提前到建批准态任务和批准计划时（§15.2）。
- Captain 的提示要求它给每个顶层任务定 repo，定不了就问人。
- agent 只能把树指向 workspace 下的仓库（12/19，Luke 同意；仅 Rust daemon）：`git worktree add` 以人的身份跑仓库自己的
  filter 和 hook。调用者不是人（Captain、leader、worker）时，`repo` 解开软链接、`..` 之后不在 workspace 下（或所在仓库的顶层不在
  workspace 下）就不生效：`task.update` 返回 `forbidden`（提示“已在 Needs you 问人”，`data.askId`），并建一个给人的 permission ask
  （作者 `system`、无 run），同一任务同一路径只建一个。人点 Allow，daemon 以人的身份设上 repo 并告诉发起的 agent；Deny 什么都不改。
  `task.create` 直接拒（先建草稿再 `task set --repo`）。人自己设不受限制。`~/.captain` 下的路径谁都不能设。
  建 worktree 和批准前再查一次：workspace 外的 repo 必须是人设的（看事件日志里最后一次改 repo 的 actor），否则 `forbidden`。
- `verify` 可以按仓库分（12/16 Luke：缺口要补）：`config.json` 里 `verify.repos` 以仓库名（workspace 下的目录）或绝对路径为键，
  值是这个仓库自己的命令列表；没有条目的仓库用共用的 `verify.commands`。按 worktree 实际来自的仓库匹配（软链接先解开）。
  命令仍只来自 `~/.captain/config.json`，不读仓库里的文件：agent 能改自己的 worktree，不能让它决定 daemon 跑什么（§22.5）。

  ```json
  { "verify": { "commands": ["make check"], "repos": { "captain-ide": ["pnpm verify"], "api": ["go test ./..."] } } }
  ```
- 新 worktree 的准备（12/19，dogfood #346：JS worktree 没有 node_modules 和 husky hooks，worker 到沙箱外装依赖，pre-commit 没跑）：
  daemon 建好 worktree 后，(1) `core.hooksPath` 是相对路径、目录在人自己的 checkout 里有而 worktree 里没有（husky 的 `.husky/_`）时，
  拷过去（只拷普通文件，拷完若出现在 git status 里就删掉）；(2) `setup.repos` 有这个仓库的命令就照跑（人写的，同 verify）；
  否则按顶层 lockfile 跑包管理器安装，**关掉生命周期脚本**，并且只在决定安装行为的文件（package.json、各 lockfile、.npmrc、
  .pnpmfile.cjs、.yarnrc*、.yarn/ 等，任意深度）和默认分支一样时才跑：daemon 在沙箱外，树的分支是 agent 写的（§22.5）。
  改过就不装，记一条 task note 让 worker 自己装。`setup.auto: false` 关掉自动安装。每步结果写 task note，失败不影响 worktree。

  ```json
  { "setup": { "auto": true, "repos": { "web": ["pnpm install --frozen-lockfile"] } } }
  ```

### 15.2 不用仓库的任务（12/17，Luke 同意）

Luke：“一个 task 不一定是写代码的，它可以是任何事”（调研、写文档、运维）。以前每个 run 都在 git worktree 里，
没有仓库的任务直到启动才失败（Luke 正式安装里的子任务 A-2：“workspace ~/repos is not a git repository”）。改为：

- 顶层任务可以标 `noRepo`（协议 1.13.0，`capi task new … --no-repo`，`capi task set <id> --no-repo`）。和 `repo` 互斥：
  设其中一个就清掉另一个。子任务跟着树走，不能单独设。树里有了 worktree 就不能再改（和 §15.1 一样）。
- 这样的树没有 worktree、分支、提交、集成分支、PR。整棵树共用一个普通目录 `~/.captain/worktrees/<顶层任务 id>/`
  （放在 worktrees 目录下，信任写入/撤销、孤儿扫描、删除都按 worktree 的路子走）。共用而不是每个任务一个：
  后面的任务要读前面任务写出来的文件，这里没有“合并”这一步。
- worker/leader 的角色提示换成无仓库版：把产出写成这个目录里的文件，不要 `git init`，不要覆盖别的任务的文件，
  evidence 写清是哪些文件。leader 照旧只读（沙箱里整个目录只读）。
- 验证：不跑 `verify.commands`（那是仓库的构建/测试），只有 verifier 按验收标准判；verifier 前后对比目录里每个文件的
  路径、大小、修改时间（代替 HEAD + `git status`），变了就作废。
- `code.*`：`code.diff` 返回 `view: none` 并说明原因；`code.tree`/`code.read`/`code.search` 直接读这个目录
  （search 的 `engine` 是 `scan`）。
- 归档不动这个目录（里面是唯一一份产出）；删除时目录非空就像有未提交改动一样拒绝，`--force` 才删。
- **12/19 改（Luke，#252，Rust v2）**：目录改到人的 workspace 里：`<workspace>/Artifacts/<标题>-<顶层任务 id 末 8 位>/`。
  dogfood 里“在 notes/ 写 todo.md”PASS 了，人却找不到文件（在 `~/.captain` 下的私有目录）。名字在第一次建时取标题，
  之后按 id 末尾找回，改名不搬家。这个目录是人的：删除任务**不删**它，也不因为里面有文件拒绝删除；归档照旧不动。
  12/19 以前建的树已经在 `~/.captain/worktrees/<id>/` 的，继续用老位置和老规则。TUI 代码页显示目录路径和文件列表。
- **仓库在任务能跑之前就要定下来**，不再等到启动时失败：
  - 建一个批准态的顶层任务（人在 TUI/CLI 建的默认就是批准态）、在批准态的树下建子任务、`plan.approve`，
    都要求树的位置能解析：`noRepo`，或 `repo`/workspace 是 git 仓库。否则报 validation 错误，提示里给出
    `capi task set <root> --repo … --expect-version N` 或 `--no-repo`，以及 `capi repos`。草稿可以先不定。
  - 把批准态的树改回 workspace（`repo: null` 或 `noRepo: false`）也要检查。
  - 新方法 `system.repos`（`capi repos`）列出 workspace 下的仓库，以及 workspace 本身是不是仓库。
    12/22 改（Rust）：文件夹里的仓库也列出来，名字就是 `--repo` 收的相对路径（`<org>/<name>`），最多往下找 3 层；
    不进仓库内部、隐藏目录、`node_modules`、`Artifacts/`。workspace 本身是仓库时只看第一层。
  - TUI 新建任务（`^b c`）：workspace 不是仓库时，第二步问“在哪个仓库”，列出仓库名，`-` 表示不用仓库。
  - `^b c` 建的是**草稿**（`phase: 'draft'`，12/17 M4 终验：以前建出来就是已批准的卡片，走不了计划审阅，只能退回
    `capi task new --phase draft`）。之后 `+` 加子任务或 `^b C` 让 Captain 拆，看过再批准；没有评审卡片时任务页 `y` 按两次批准，
    同 plan 页的 `y y`。一步就能做完的任务也要先写 brief 和验收标准（`m` 菜单里改），`plan.approve` 对没有子任务的草稿也这样要求。
    草稿节点的菜单不给“启动 run / 换模型重跑 / 标为完成 / 验收”，`t` 也拒绝并提示先按 y 批准。
  - Captain 的提示：不是仓库里的代码的活用 `--no-repo`；拿不准用哪个仓库、或要不要仓库，就问。
- 调度器顺带修（同一段代码，12/17 Luke 的安装暴露）：启动失败的 stuck ask 每个任务只留一条（以前每次 daemon 重启
  就多一条，3 次重启攒了 9 条），之后成功启动就关掉它；leader 启动失败也建 ask（以前只写日志）；ask 正文带上错误的 hint。

Agent 相关的两项（12/15，Luke 定，`daemon/src/agentConfig.ts`）：

- `agents.userMcp`（Rust daemon 12/21，默认 `true`）：用户自己的 MCP server 和 claude.ai 连接器；`false` 时用 `--strict-mcp-config`。
- `agents.loadUserSettings`（TS 默认 `false`；Rust daemon 12/21 起默认 `true`，Luke 要全部打开）：`false` 时agent 启动带 `--setting-sources project,local`，不加载用户自己的
  `~/.claude/settings.json`（全局 hooks、插件、权限规则、env），免得给自己会话写的 Stop/SessionStart hook 跑进 agent。
- `agents.permissionMode`（12/20，Luke："所有任务都弄成 Auto Mode"；`"auto"` 默认 | `"acceptEdits"`）：worker 和
  trial 变体用 Claude 的 auto mode 启动：规则没覆盖的调用由 Claude 的分类器放行或拦下，拦下的回给 agent 自己换路，不进
  Needs you；连拦 3 次 / 共 20 次后 Claude 退回询问，才走 PermissionRequest → Needs you。deny 列表（DANGEROUS_BASH、
  trial deny、STAY_ON_TASK_BRANCH）在分类器之前生效，沙箱照旧。12/21 起（Luke："所有的 agents 默认改为 auto
  mode"）Captain、leader、verifier、plan check 也用 auto：它们的 `--tools` 列表、deny 规则、只读沙箱照旧；原来
  dontAsk 直接拒掉的调用改由分类器判。两道锁保留：用户自己的 MCP 写操作仍由 `capi hook PreToolUse --user-mcp` 拒掉
  （没人看着，发出去的邮件收不回）；auto 下工作目录里的编辑不过分类器，所以 Captain 的 Write/Edit 由
  `capi hook PreToolUse --writes-only <drafts>` 限在 drafts 目录。没批准的 connector 工具仍由代理拒。`"acceptEdits"`
  恢复旧的分法（worker 问人，这几个角色 dontAsk）。`/auto-mode-setup` 在 agent 里关掉（它的对话框没人答，还会写
  `~/.claude`）。
- `agents.models`（12/25，Luke："可以在 planner、worker 和 verifier，就是选用 Codex或者是 Claude。然后还有 leader"）：
  `{"leader": …, "worker": …, "verifier": …}`，值是模型名，名字决定用哪个程序；`"claude"`、`"codex"` 是各自的默认模型。
  写计划的就是 leader，所以没有 planner。顺序：人在任务上（或它上面）选的 > agent 按大小给的（选了 Codex 时，haiku、sonnet
  这种 Claude 的大小不算，只留 effort）> 这里的选择 > 默认。已经跑过的任务留在原来的程序上，另一个接不了它的会话。
  那个程序还当不了的角色，选择不生效（现在 Codex 能当 worker 和 verifier）。每次启动时读，不用重启。
  没选过时：Claude 没装或没登录、而 Codex 已登录，Codex 能做的角色就用 Codex；其他情况用 Claude。登录状态问程序自己
  （`claude auth status`、`codex login status`，不调模型）。
- `agents.workerLimits`（`"auto"` 默认 | `"personal"` | `"sandbox"`）：worker、verifier 的命令由 Claude 的 auto mode 判断。12/23 到
  12/24 的默认是 `personal`（Luke 在卡片上选了"只保护个人配置和密钥"）；真实仓库的测试要用 Docker 和云登录，它拦下的几乎都是正常命令，
  Luke 12/24 定："我想把sandbox取消了""就靠cc的auto mode自己判断吧"。
  - `personal`：沙箱反过来用，文件和网络全开，只关一张短名单：不能写 shell 配置、`~/.ssh`、`~/.gitconfig`、`~/.claude`、
    LaunchAgents、`~/.npmrc` 这类登录文件和 Captain 自己的文件（整个 `~/.captain`，只留自己的工作目录和 socket；其他任务的 worktree 按名字的模式挡，启动后新建的也算），碰不到用户的其他终端（`/dev/ttys*`，那里可能正在输密码），不能读 Captain 的密钥、`~/.ssh` 的私钥、`~/.aws` 等登录信息。Bash 由沙箱挡，
    Edit/Write 由 `--keep-out` hook 对同一张名单问人（沙箱管不住它们；不用 deny 规则，因为 Claude 会把它也用在 `>>` 上，点了允许
    也过不去）。真要碰时出一张卡片：Bash 用 `dangerouslyDisableSandbox` 重跑，Edit/Write 自己就会问。私钥和云登录信息另有 Read deny
    规则。`kill`、`ps`、`pgrep`、`lsof` 不进沙箱（沙箱看不到别的进程，worker 停不掉自己起的服务），由 auto mode 判断。
    起因：测试里 auto mode 让 worker 直接改了真实的 `~/.zshrc`。`enableWeakerNetworkIsolation` 要开，否则 `go`、`gh` 校验不了证书。
  - `auto`：没有沙箱，只剩 auto mode。它是模型的判断，不是墙：agent 能读到用户的密钥和云登录，测试里 worker 改过真实的 `~/.zshrc`，
    提示词要求别碰这些，但没有东西强制。用户配置的 verify 命令这时也不进沙箱（`worker_jail`），否则同一条命令 worker 能过、检查过不了。
  - `sandbox`：12/23 之前的限制。没有 `permissionMode: "auto"`、或 `agents` 读不出来时也是它。
  - 前两种都保留和"活怎么落地"有关的规则（`LANDING_BASH`、`STAY_ON_TASK_BRANCH`：不合并 PR、不推默认分支、不换分支、不动
    daemon）和 `--keep-out`；都开 `denyInsteadOfPrompting`：连拦 3 次后只由 hook 问人，卡片不过期（否则终端里 2 分钟后自动拒绝，
    卡片还开着，点了没用）。daemon 的 verify 命令只有 `auto` 时不进沙箱。
  - trial 变体和它的 verifier 跟着同一个开关（12/24），不许推送、开 PR 的规则（`TRIAL_DENY`）照旧。
  - leader：`auto` 时网络、Docker、登录信息全开，只留一条，不能写仓库（`Confine::ReadOnly`；拦住 Bash 里的 `>` 只能靠沙箱），也不能
    申请离开沙箱，所以不出卡片，提示词让它把改动交给任务。其他两档时沙箱照旧。Captain 的沙箱不变：它的 Bash
    本来只能跑 `capi` 和几条查看命令（`--plain-bash`），放开也用不上。follow-up 会话一直用原来的沙箱（§22.2）：它不经
    auto mode，没有人判断它的命令。
  - verifier 跟着这个开关走：`auto` 时没有沙箱，`personal` 时用同一个沙箱，只有仓库自己的命令能到外面重跑，`sandbox` 时照旧。它仍然
    没有 Edit/Write，危险命令全部照拒，它的请求从不变成卡片，直接拒绝；动了工作目录，结论作废。
- 每个 run 有自己的临时目录（12/23，所有角色）：`/tmp/capi-<uid 的 36 进制>/<8 位>`，用 `CLAUDE_CODE_TMPDIR` 交给 Claude。Claude 默认的
  `/tmp/claude-<uid>` 是这个用户所有会话共用的，一个 worker 在那里改掉过别的会话的文件。路径必须短：
  `<目录>/claude-<uid>` 超过 44 个字符，Claude 会不声不响退回共用目录（2.1.357 实测）。目录名记在 `runs/<id>/tmp-dir`：恢复会话沿用
  原来的，删任务时一起删，run 结束 7 天后清掉，没记在那里的一概不删。`personal` 沙箱和 `--keep-out` 挡住其他 run 的目录；共用目录
  本身不挡。
- `mcp.servers` + `mcp.roles`：按角色给 agent 配 MCP server（Claude 的 `mcpServers` 格式），每个 run 写一份 0600 的
  `runs/<id>/mcp.json` 用 `--mcp-config` 传入，工具免审批。密钥只写引用 `{{secret:name}}`，内容在
  `~/.captain/secrets/name`，每次 spawn 时读；沙箱和 Read/Edit 规则都挡住这个目录和 run 的 mcp.json。只读靠 token 的
  scope 保证（如 Atlassian 只给 read/search 权限组），Captain 不按工具名拦。钥匙串版的密钥（§18.3）还没做，这是过渡。

```json
"mcp": {
  "servers": { "atlassian": { "type": "http", "url": "https://mcp.atlassian.com/v2/mcp",
                              "headers": { "Authorization": "Basic {{secret:atlassian}}" } } },
  "roles": { "captain": ["atlassian"] }
}
```

**Connector（app 里登录的 MCP server）**。上面的 config.json 写法要人自己弄 token；Atlassian 这类只给 OAuth 的
server 用 connector：在 app 的 Connectors 页（或 `capi connector add/login`）加一个 https 地址，daemon 自己做
OAuth 2.1：401 里的 `resource_metadata`（RFC 9728）→ 授权服务器元数据（RFC 8414）→ 动态注册（RFC 7591）→
PKCE S256 + `resource` 参数，回调落在 daemon 自己的 web 端口 `http://127.0.0.1:<port>/oauth/callback`。token
（含 refresh token）存在 `~/.captain/secrets/connectors/<name>.json`（0600），列表在 `~/.captain/connectors.json`
（不含 token，沙箱禁写）。agent 的 mcp.json 只拿到 `http://127.0.0.1:<port>/mcp/<name>` 和**自己 run 的 token**；
daemon 的代理按 run token 查角色（不在 connector 的 roles 里就 403，带 Origin 头的请求一律拒绝），换上真 token
转发，过期前 60 s 刷新，上游 401 时刷新重试一次。所以 agent 永远看不到 OAuth token，run 结束 token 就作废。
在别的设备上点授权时，浏览器跳到的是那台设备自己的 127.0.0.1，daemon 收不到；这时把浏览器停下的地址粘回 app（或
`capi connector complete '<url>'`），daemon 用 state 对上发起的登录再换 token。登录链接 30 分钟有效。
connector 以人的身份登录，所以它的工具默认**每次都要审批**（进 Needs you），建 issue、改页面这类写操作不会悄悄
发出去；只有在 connector 的 `autoApprove` 里列出的工具才免审批。只读的调用例外（12/22，见下），不用列。config.json
里手写的 server 自带 token 和 scope，仍然整台免审批。
**读取不用问（Luke 12/22："All the read access should be allowed"）**。判断在 `captain_protocol::reads`，三处共用：
`capi hook PreToolUse`（worker 带 `--mcp-reads`，不问人的角色带 `--user-mcp`）、daemon 对 PermissionRequest 的回答、connector 代理。
WebSearch、普通 http(s) 地址的 WebFetch、名字读得出是查询的 MCP 工具（`get_…`、`search…`）直接放行；跑 SQL 的工具看语句本身，
只有一条且只含已知只读词和函数的才算读。查询动词要在动词的位置上（开头，或紧跟产品名），参数里选了别的动作、带请求体或带看不懂的语句也不算读。分不清的按写处理：worker 走原来的分类器或卡片，其他角色拒绝。名字里带
secret / password / token、连接串、cookie、浏览器存储、API key 或环境变量的工具也不算普通读取。hook 看不到 MCP 的 `readOnlyHint`，所以按名字判断：一个名字叫 `get_x`
却会改东西的工具会被放行。leader 和 verifier 因此有了 WebFetch、WebSearch；Captain 没有，查资料是任务的事。
Claude 仍然发来 PermissionRequest 的，由 daemon 再判一次（`claude_code/read_only.rs`、`shell_read.rs`）：读文件，以及沙箱外每个词都认识的
只读命令（`df`、`du`、`ls`、`ps`、`docker ps`、`kubectl get`、对外网的 `curl` GET、`gh pr view`…，可以用 `&&`、`;` 和过滤管道连起来）。
重定向、命令替换、没列出的参数一律照旧弹卡。沙箱外打印文件（`cat`）和 `git` 也照旧弹卡：前者只可能多读到 Captain 自己的密钥，
后者会执行目录配置里写的程序。
任务自己仓库的命令（make 目标、包脚本、测试和构建、`docker compose`、提交）在沙箱外也不弹卡（Luke 12/24："本repo的命令不用block啊"，`shell_own.rs`），
只要整行没有写明任务文件夹以外的路径，也不是发布、部署或安装到系统。这不是一道墙：这些命令跑的是 agent 可能改过的代码，能做本人能做的一切；
沙箱内能连 Docker 也一样，容器可以挂载任意文件夹。`workerLimits: sandbox` 时照旧弹卡。放密钥、密码的文件不算普通读取，但这只影响已经弹出来的请求：agent 用 Read 读 `~/.ssh` 本来就不问，不为此加卡（Luke 12/22："不加"）。Captain 自己的文件另外再按解析后的真实路径查一次，碰到就照常弹卡。
同名时 config.json 的条目优先。这偏离了 §2「配置文件，不做设置 UI」：OAuth 必须走浏览器，Luke 12/15 选了在
app 里做。

一个 daemon 只管一个工作区（v1 决定，review 指出初稿这里自相矛盾）。daemon 通过 launchd 启动时没有用户
shell 的 `PATH`，所以 `claude.bin` 必须是绝对路径；`capi daemon install` 用 `which claude` 填好，并把用户
shell 的 `PATH` 记进 plist 的 `EnvironmentVariables`（agent 要用 git、gh、node 等）。
由 Claude 会话执行安装时，该会话自己加的目录（`~/.claude/` 下两层及更深，如 `rm-guard/<hash>`；`~/.claude/local` 除外）不记进去；
每次安装或升级都重写这一项，所以旧 plist 里已有的也会被清掉。

## 16. 里程碑（先做最小能用的）

每个里程碑结束时，Luke 用它干一天真活；替代不了旧系统的部分就不往下走。

**M0 · 骨架与风险验证（3–4 天）**
第一天：`claude --bg` spike（§8.2 决策点）和会话消息 socket 能否投递。
之后：pnpm workspace；daemon 用固定 Node 跑 node-pty + better-sqlite3 + 迁移；launchd 安装/拉起/崩溃重启；
socket 握手；`capi` 冷启动；Electron 里一个 xterm attach 到 daemon 里的 `claude`，关窗再开屏幕正确。
**实测**：Captain 的 headless 长寿进程（stdin stream-json 持续喂消息、排队行为）以及 headless ⇄ pty 交替 `--resume`（不通过则 Captain 退回终端会话，见 §11）；Stop/StopFailure/PermissionRequest hooks、statusLine 拿成本和上下文、headless xterm 序列化
Claude TUI 的效果、kill daemon 后 `--resume` 恢复、launchd 下钥匙串登录是否可用。
**公司电脑实测**（§7.8）：tarball 里的 ad-hoc 签名 Electron 能否启动；官方 Node 能否加载原生模块；浏览器能否访问 `127.0.0.1:<port>`；Chrome 能否以远程调试端口启动（§20.7）。两种界面都被拦就退到纯终端（§7.8）。
任何一项不成立先改设计。

**M1 · 最小闭环（约 1 周）**
core：tasks / runs / events，`task new/set/child/done/log`、CAS。
Claude adapter：spawn / send / kill / hooks 状态。
方法表 + 生成的 `capi`（`--json`、退出码、`whoami`、`schema`）。
UI：首页平铺顶层任务 + 任务详情（可交互终端、消息/接管）。手动派发。`ui` 从第一天就只经 `Transport`（§9.4），先只接 Electron。
→ 能建任务、点 Run、关窗口、过会儿再开看到它干完。

**M2 · Captain + Needs you + 恢复 + 沙箱 + 浏览器版（约 2 周）**
对账 + 会话恢复 + hook spool；护栏表和令牌；`--dry-run`、幂等键；Captain 长寿 headless run + 聊天气泡对话坞（含原始事件视图；“在终端里打开”时间够就做）；
`asks` 收件箱（列表形式，含 route_to）；首页徽标聚合；Reaper；手动归档 / 删除和孤儿扫描（§5.9）；成本和上下文；checkpoint/prime；
已结束 run 的回放；决定自动入 wiki（先只存）；GitHub PR 轮询 + 全局订阅（替代现在的 PR Watcher，§14）。
agent 沙箱和用户凭据（§22.2、§22.3）；浏览器版（WebSocket 传输、一次性登录、Host/Origin 校验，§9.4、§22.6）；`install.sh` + 离线签名 + `capi self-update`（§7.8）。
→ 到这里应该能替代旧 Captain 的日常用法。

**M3 · 任务树视图（约 1 周）**
运行态树：TUI 方框树为主，网页版简单版（Luke 12/16，§9.5；原计划的 React Flow + ELK 不做）；wave/关键路径在 core 里派生；leader；Scheduler 自动派叶子；
headless verifier + verdicts（含交叉验收，§21.1）；Needs you 的"逐棵树 review"模式；最小产物面板 + PR 自动挂接；任务级事件订阅（§14.4）；代码阅读第一步：run 改动 diff、PR diff、文件查看、搜索（§19.6）。

**T1–T3 · `capi tui`（Luke 12/16 插入，docs/proposals/TUI.md §9）**
T1（约 6–7 天）：Home（Needs you、Captain 聊天、主任务 + 进度、方框树、只读 Links）、任务页（树 + 节点详情 + 嵌入真终端，进终端即接管 §6.2）、`capi run attach`。T2：Links 动作、plan 页（依赖 M4）。T3：鼠标、通知。完成标准：Mac mini 真机冒烟（真 Claude）+ 录屏。

**M3.5 · Dashboard（约 3–4 天）**
内置 widget 和数据源、钥匙串密钥、热加载、`capi dashboard`、批准流程（§18.6）。

**M4 · 计划评审**
可编辑计划树（模型/effort、右键菜单、拖拽改父）；`plans` 散文 + 生成 PLAN.md；锚定评论；Approve 物化。

**M4.5 · 内嵌浏览器（约 1 周）**
daemon 管理的 Chrome、screencast 面板、`capi browser`、按任务树隔离的 profile、主机白名单、接管（§20.8）。

**M5 · Wiki 与产物**
Wiki 页面、FTS、superseded、标签和链接角色；产物面板按类型分组完整版；git 快照导出；模型实验：trial、`capi trial`、预算、对比视图和 ★ 选定（§21）。
Dashboard 的 status、embed（§18.6）。代码阅读：PR 版本对比、tree-sitter 跳转、大纲、路径链接（§19.6）。

**M6 · 加固**
drain 升级做完整（之前手动）；回滚和回放工具；第二个 adapter（验证接口是否真的模型无关）；
可选：方法表暴露成 MCP server、对端进程校验（R10）、拆 `ptyd`（§7.6）。

## 17. 测试策略

**两层（Luke 12/14 定）：单元测试 + 黑盒测试。** 两层都不依赖真实 LLM。依赖 Claude Code 真实行为的部分另有契约测试兜底（17.4）。

原则：尽量把要测的东西放在确定性的代码里（路由、状态机、调度、权限都是代码，不靠 LLM），这样绝大部分行为都能被这两层稳定覆盖。

### 17.1 单元测试

- **范围**：`protocol`、`core`、`adapters` 的全部，以及 `daemon` 里的纯函数（订阅谓词、通用字段比较、合并与限速、handler 选择、
  按任务树 diff 的计算逻辑）。
- **做法**：vitest；`core` 用内存 SQLite；adapters 用从真实 Claude Code 录下的 hook / stream 样本（fixtures）。
- **性质测试**（fast-check）放在这一层：随机命令序列 → 从事件回放重建的状态表与原表完全一致；CAS 冲突一定被拒；
  派生函数（ready、wave、关键路径）与暴力算法结果一致；方法表完整性（每个方法有权限、CLI 注解、示例）。
- **要求**：快（整套几秒），每次提交跑，不碰进程、网络、git、文件系统。

### 17.2 黑盒测试

**只从外部接口驱动和断言**：`capi` CLI（主要）、daemon socket 协议、必要时 Electron 界面（Playwright）。测试代码**不 import 任何内部模块**
（dependency-cruiser 检查 `test/blackbox/**` 只能依赖 `protocol` 和测试工具）。

**测试环境**：每个用例起一个隔离的世界：

| 组件 | 做法 |
|---|---|
| daemon | 真实的 `captaind` 进程，`CAPTAIN_HOME` 指向临时目录；launchd 相关用临时标签，钥匙串用临时钥匙串 |
| agent | **假 agent**（17.3），通过 `fake` adapter 接入，和真 Claude Code 走同一条 Supervisor / pty / hook 路径 |
| GitHub | 假 GitHub：一个本地 HTTP 服务回放 GraphQL / REST 响应，`PATH` 前面放一个假 `gh`，把请求转给它 |
| 其他数据源 | 假 HTTP 服务、临时文件、脚本命令 |
| git | 临时仓库 + 本地 bare 仓库当 remote |
| 时间 | daemon 支持测试时钟（只在测试构建里开放的 `system.clock.advance` 方法），轮询间隔、合并窗口、升级超时不用真等 |

**断言只看外部可见的东西**：`capi … --json` 的输出和退出码、`capi events tail` 的事件、假 agent 收到的输入、git 仓库状态、
进程表、Electron 界面。

**写法**：一个小测试工具 `test/blackbox/harness.ts`：

```ts
test('PR CI 失败：子任务 agent 处理，leader 知会，30 分钟无动静升级', async () => {
  const w = await world({ agents: { worker: 'fix-ci.yaml', leader: 'idle.yaml' } });
  const t = await w.cap('task new "Add login" --parent', w.root, '--json');
  await w.cap('run start', t.id);
  await w.github.openPr({ branch: `captain/${t.id}`, checks: 'failure' });
  await w.clock.advance('5m');                                    // 一轮轮询
  expect(await w.agent('worker').received()).toContain('CI 失败');
  expect(await w.agent('leader').received()).toContain('知会');
  await w.clock.advance('31m');
  expect(await w.cap('event list --kind pr.ci_failed --json')).toMatchObject([{ handler: 'leader' }]);
});
```

**黑盒用例清单**（按领域，随里程碑增加）：

- **runs**：起 run → 关客户端再连 → 屏幕一致；send 在 working 时排队；权限对话框时不注入按键；kill 清掉整棵进程树。
- **对账与恢复**：`kill -9` daemon → launchd（测试中由 harness 模拟）拉起 → run 标记正确、会话恢复、hook 经 spool 不丢、孤儿进程被清。
- **drain 升级**：有 run 在跑时升级，等到 idle 才切换，新 daemon 恢复全部会话。
- **CLI 契约**：每个命令的 JSON 信封、退出码、`--dry-run` 不写库、幂等键重放结果一致、权限表（worker 改别人的任务 → 退出码 5）。
  `capi schema` 的输出和金标文件比较，防止无意的破坏性改动。
- **订阅**：基线不发事件、去重、合并窗口、限速、风暴保护、handler / claim / 升级、分支租约拒绝非持有者 push。
- **数据源**：通用字段比较、`source test` 干跑、错误退避只发一条 ask。
- **git 与 diff**：集成分支、子任务 PR 合并后父任务整体 diff 正确、按子任务筛选正确。
- **Captain 对话坞**：来源打标与折叠规则（用假 agent 的 headless 模式输出 stream-json）。
- **界面（Playwright）**：只覆盖关键流程（建任务 → Run → 关窗再开 → 看到结果；Needs you 回答；计划批准），以及"每个 UI 动作恰好调用一个方法"。Electron 和浏览器两种外壳各跑一遍。
- **浏览器版安全**：没有 cookie → 401；错误 `Host`（模拟 DNS rebinding）→ 拒绝；错误 `Origin` 的 WebSocket 握手 → 拒绝；一次性码重放 → 拒绝；监听地址只有回环。
- **清理**：归档后首页不显示、恢复后回来；删除后 DB 里没有残留行、文件和 worktree 被清掉、wiki 链接变成墓碑；删除中途 `kill -9` daemon，重启后清理接着完成；有未提交改动的 worktree 拒绝删除。
- **安装**：在临时 HOME 里跑 `install.sh --from <tarball>`：签名不对拒绝安装；重复运行幂等；`capi uninstall` 清干净。

**混沌**是黑盒测试的一个变体：同一批剧本，在随机时刻 `kill -9` daemon，跑完检查 17.5 的不变量。每晚用多个随机种子跑。

### 17.3 假 agent

`test/fake-agent/` 是一个小 Node 程序，按剧本（YAML）扮演 Claude Code：
- 在 pty 里打印类似 TUI 的输出、读输入；headless 模式下输出 stream-json；
- 按剧本调用 `capi hook <event>`，payload 用 adapters 的 fixtures（和单元测试同源）；
- 能模拟：权限对话框、目录信任对话框、长时间无输出、后台子进程（脱离进程组的 dev server）、崩溃、对 SIGHUP 的不同反应、
  条件分支（"收到包含 X 的输入后做 Y"）。

```yaml
- emit: { hook: SessionStart }
- print: "Working on task…"
- emit: { hook: Stop }
- wait_input: { contains: "CI 失败" }
- spawn_detached: "sleep 3600"     # 检查清理脱离进程组的后代
- git: { commit: "fix ci", push: true }
- emit: { hook: Stop }
```

### 17.4 契约测试（唯一碰真实 Claude Code 的地方）

假 agent 只和我们对 Claude Code 的理解一样好。`pnpm test:contract` 用真实 `claude` 和最便宜的模型跑几个极小任务，检查 hook payload、
statusLine 字段、stream-json 事件、`--resume`、headless 长寿进程、`--settings` 合并 hooks 是否还符合假设，并把新录到的样本更新进
fixtures（单元测试和假 agent 随之更新）。同时录 pty 原始字节流，用于终端保真度测试（前半段写入 headless → serialize →
写入新终端 → 再写后半段，与一次性写完逐格比较）。

它花钱、需要登录，所以不在每次提交跑：Claude Code 版本变化时（daemon 启动发现版本变了会在 Needs you 提示）、以及每周一次，
在 Luke 的 Mac mini 上跑。

Captain / leader 协调行为的质量（LLM 本身做得好不好）不在这两层里测，靠自用和以后可能加的少量评测场景。

### 17.5 不变量（黑盒和混沌共用）

- 没有孤儿进程：所有活着的进程都对应一个活跃 run；
- 每个 run 的状态合法，且符合转移表；
- 假 agent 发出的每个 hook 都在事件表里；
- 每个投递要么送达、要么升级、要么被 claim，不悬空；
- 同一分支任何时刻至多一个租约持有者；
- `PRAGMA integrity_check` 通过，回放重建的状态与当前表一致。

### 17.6 CI

- **Linux runner**：lint、类型检查、dependency-cruiser、许可证检查、全部单元测试（带覆盖率门槛，§17.8）。
- **macOS runner**：全部黑盒测试（含 pty、launchd 模拟、临时钥匙串）、Playwright 关键流程。
- **每晚**：混沌（多个随机种子）。
- **Mac mini（自托管或手动）**：契约测试；每晚真机冒烟测试（§17.9）。

### 17.8 覆盖率门槛

单元测试（`pnpm test:unit`，也就是 `pnpm verify` 和 CI 的 checks job）始终带 v8 覆盖率跑，低于门槛就失败。

- **统计范围**：`packages/*/src/**` 的全部源文件，没被任何测试加载的文件也算（按 0% 计）。新加一个没有测试的文件会拉低数字。
- **按包设门槛**：lines / statements / functions / branches 四项各一个下限，写在根目录 `vitest.config.js`。各包差别很大
  （`adapters`、`protocol`、`core` 在 90% 上下，`ui`、`desktop` 只有二三十），一个全局数字会让好的包随便掉、差的包永远红。
- **只升不降（ratchet）**：下限 = 实测值向下取整再减 1。留 1 个点是因为 `daemon` 有依赖时序和平台的分支，CI runner 上量出来的
  branches 比本地低 0.2（55.97 对 56.1），不留余量门槛会因为噪声而不是因为少了测试而红。某个包变好以后跑 `pnpm coverage:ratchet`，
  vitest 把超过的下限改成新值（同样取整减 1），
  随改动一起提交。不为了让检查通过而降低下限；确实要降（比如删掉一批有测试的代码，剩下的比例自然变低），单独说明理由。
- **`ui` 和 `desktop` 的数字偏低是预期的**：它们主要靠 Playwright（e2e job）测，单元覆盖率看不到那部分。门槛只防止继续下滑，
  不代表界面没测。
- **黑盒测试不计入**：黑盒起的是真实 `captaind` / `capi` 子进程，vitest 的覆盖率只看测试进程本身。技术上可行
  （给子进程设 `NODE_V8_COVERAGE`，再用 c8 合并报告；Node 的类型擦除保留源码位置，不需要 source map），但它统计的是
  "被执行到"而不是"被断言到"，作为门槛意义不大。以后需要时作为只看不拦的报告加，不进门槛。

第一次测量（12/15，275 个单元测试）：

| 包 | lines | statements | functions | branches |
|---|---|---|---|---|
| protocol | 96.4 | 95.9 | 97.6 | 78.2 |
| core | 90.5 | 87.2 | 93.4 | 75.1–75.4 |
| adapters | 99.5 | 94.4 | 100 | 85.7 |
| daemon | 70.5 | 67.8 | 66.3 | 56.1 |
| cli | 73.8 | 72.3 | 72.8 | 63.8 |
| ui | 26.5 | 26.4 | 30.2 | 19.6 |
| desktop | 44.5 | 41.4 | 35.5 | 37.6 |

`core` 的 branches 随性质测试的随机种子在 ±0.3 内浮动，`daemon` 在本地和 CI 之间差 0.2，其余各项多次运行一致。

### 17.9 真机冒烟测试（Luke 12/15 要）

黑盒测试用假 agent，从没在真机上用真 Claude Code 从零装一遍走完整流程；Luke 自用时撞到的问题（hook 调旧名 `cap`、全局 hooks 混入、
Captain 不回复）都在这条缝里。`node test/smoke/run.ts` 补这一层：

- **从零安装**：用本 checkout 构建 tarball、一次性密钥签名，`install.sh` 装进临时 HOME（`~/.captain-smoke/home`）和独立的
  CAPTAIN_HOME，launchd 标签 `dev.captain.daemon.captain-smoke`、端口 4891、关 GitHub watch，不碰真实 `~/.captain`、`~/.local/bin/capi`
  和正式服务。`--release <tag>` 改走发布版的真实 install.sh 和正式签名。daemon 在 launchd 下仍用真实 HOME，因为 Claude Code 的订阅登录
  换了 HOME 就失效（Mac mini 实测）。
- **关键用户路径（12/23 起走桌面版和 `capi`；TUI 已删，网页版不再维护）**：桌面版用 driver 版的真窗口：打开并连上 → daemon 重启后自己
  重连 → ⌘N 写一句话交给 Captain，它建出任务 → 任务页的终端里是真 Claude Code → 在主页回答一张"等你"卡片 → 侧栏右键把任务标为完成 →
  关掉窗口、停掉 daemon，再打开 app 时它自己把 daemon 启动。`capi` 走 app 没覆盖的几步：Captain 拆成三个子任务并回复 → 启动一个 run，
  真 Claude Code 答出 → 再问一句，看到答案 → 停 run → Captain 从 daemon 读 PR 状态。最后 `capi uninstall --purge`。
- **每步截图 + 独立验收**：脚本每步截图；结束后另起一个 `claude -p`（只有 Read 工具，不加载用户设置、hooks、MCP），只给它每步的动作、
  预期、截图和文字证据，不给脚本和脚本自己的判定，逐步判 pass / fail / unclear。脚本全过且验收者每步都同意才算通过。
- **便宜模型**：Captain、worker、验收都用 haiku（Luke 12/16 定；都可改）。这要求 `capi daemon install` 把
  `CAPTAIN_WEB_PORT`、`CAPTAIN_DEFAULT_MODEL`、`CAPTAIN_CAPTAIN_MODEL`、`CAPTAIN_GITHUB_WATCH` 也写进 plist（重装时沿用旧值），
  在 config.json（§15）出现之前它们只能靠环境变量。
- **两组路径，可以单跑也可以连着跑**：`--cli` 只走 `capi`，不开窗口、不截图，验收 agent 读命令输出，每次修完就跑；`--desktop`（默认）
  走桌面版，每步截图；每晚在同一次安装上两组都跑。报告里有每步用时、验收用时和总用时。
- **定时**：`test/smoke/schedule/install.sh` 在 Mac mini 装一个每天跑的 LaunchAgent（`dev.captain.smoke`），对一个专用 checkout
  重置到 origin/main 再跑，把结果交给 `nightly-smoke.yml`：失败时由它开/追加 GitHub issue（标签 `smoke-test`）并 @Luke，下次通过自动关闭；
  早上 7 点还没收到结果也算失败。不从 Mac 直接开 issue：那是 Luke 自己的账号，GitHub 不会通知他。

**没覆盖（缺口）**：任务树视图、计划评审和 Approve（这里的"plan"只是 Captain 用 CLI 建子任务）；leader / Scheduler
自动跑树；connector（新 home 的 OAuth 需要人点）；真 Claude 下的权限 ask；checkout 模式下 install.sh 的 Node 下载。

### 17.7 薄弱处（诚实版）

- **LLM 行为不在测试范围内**：两层测试保证"系统按规则运转"，不保证"Captain 做出好的决定"。这正是坚持把路由和权限放在代码里的原因。
- **假 agent 会过时**：真实 Claude Code 变了而 fixtures 没更新，黑盒测试会一直绿。契约测试是唯一防线，而它不是每次提交都跑。
- **macOS 专属部分**（真 launchd、真钥匙串、App Nap）在 CI 里只能模拟，最终靠自用发现。
- **黑盒测试比单元测试慢、更容易不稳定**：靠测试时钟、隔离的世界和固定随机种子压住；界面层只测关键流程。
- **起步顺序**：M0–M1 先写假 agent、黑盒 harness、core 的性质测试和对账不变量，这几样最能挡住"数据坏了 / 进程丢了"这类最难修的问题。

## 18. 扩展性：Dashboard

Luke 喜欢 Herdr 那种 agent 能从内部改 UI 的开放性，但**只限定在一个叫 Dashboard 的面板里**。核心界面
（首页、任务树、任务详情、计划、wiki、对话坞）是固定的，不开放修改。Dashboard 用来自由接入外部数据，
比如他服务的 metrics、日志。

### 18.1 组成

Dashboard 是应用里的一个独立页面（也可以停靠在首页右栏），由三样东西组成，全部是 `~/.captain/dashboard/`
下的文件：

```
~/.captain/dashboard/        # 一个 git 仓库，daemon 每次重新加载前自动 commit
  dashboard.json             # 布局和 widget
  sources.json               # 数据源
```

**数据源**：就是 §14 的数据源实例（`http-json`（含 Prometheus 预设）、`command`、`github-pr`），外加流式的 `log-tail` 和直接读 core 的 `captain` widget，
定义只写一次，同时可以驱动事件订阅和 widget。网络请求、执行命令、拿密钥都在 daemon 端完成，前端只拿到最新快照。

**widget（在前端渲染）**。先用声明式的内置类型，覆盖大多数需求，agent 也最容易写对：

| 类型 | 用途 |
|---|---|
| `stat` | 一个数字加阈值颜色（QPS、错误率） |
| `timeseries` | 折线图 |
| `table` | 表格 |
| `logs` | 日志流，可过滤、暂停 |
| `status` | 一组服务的健康灯 |
| `markdown` | 说明文字、链接 |
| `embed` | 嵌入一个外部页面（比如已有的 Grafana 面板） |
| `custom` | **以后**：自定义 React 组件，跑在 sandbox iframe 里（§18.6） |

```json
{
  "widgets": [
    { "id": "api-qps", "type": "timeseries", "title": "API QPS",
      "source": "prom", "query": "sum(rate(http_requests_total{job=\"api\"}[1m]))",
      "layout": { "x": 0, "y": 0, "w": 6, "h": 4 } },
    { "id": "api-logs", "type": "logs", "source": "api-log", "filter": "level>=warn",
      "layout": { "x": 6, "y": 0, "w": 6, "h": 8 } }
  ]
}
```

- 布局是网格，可以拖拽调整，拖完写回 `dashboard.json`。
- **热加载**：daemon 监视目录，文件一变就校验（zod）并重新加载；校验失败时那个 widget 显示错误，其他照常。

### 18.2 agent 怎么改

- 全部经 CLI，和其他功能一样：`capi dashboard widget add/update/remove`、`capi source add/test`（§14.7）、
  `capi dashboard reload`、`capi dashboard errors`。agent 也可以直接改文件，效果相同。
- `capi dashboard read <widget> --json`：**agent 也能读 Dashboard 的数据**。比如 worker 部署完后自己看一眼
  错误率有没有升，这比让人盯着更有用。
- 典型流程：Luke 对 Captain 说"把 api 服务的 QPS 和 warn 以上的日志放到 dashboard"，Captain 派一个 worker，
  worker 加数据源、加 widget、用 `source test` 验证、热加载后 Luke 马上能看到。

### 18.3 密钥

服务的 metrics 和日志往往要凭据，而 Dashboard 文件会被 agent 编辑、进 git，项目还要开源。所以：

- 密钥**不写进任何 Dashboard 文件**，存在 macOS 钥匙串，经一个签名的小 helper 写入和读取（不走 argv，§22.8）。
  文件里只写引用：`"headers": { "Authorization": "Bearer {{secret:prom_token}}" }`。
- 每个密钥定义时绑定允许使用的主机：`capi secret set prom_token --hosts prom.internal:9090 --from-stdin`。
  daemon 只在发往这些主机的请求里替换它，防止一个被改过的数据源把密钥发到别处。`command` 类型通过环境变量拿密钥。
- 只有 `user` 能设置、查看、删除密钥。agent 通过 `capi` 只能按名字引用；前端永远拿不到密钥，只拿到数据源返回的结果。
- **边界说明**：在 agent 沙箱禁止钥匙串访问之前，同用户进程可以直接调 helper 或钥匙串，"agent 读不到值"只是防误用（§22.8）。
- 跨主机重定向不带凭据；密钥不能放进 URL query。

### 18.4 需要 Luke 点头的改动

Dashboard 大部分改动直接生效，但以下几种会先进入"待批准"，在 Needs you 里给 Luke 一条带 diff 的 ask：

- 新增或修改 `command` / `log-tail` 命令数据源（它们是 daemon 以 Luke 身份定时执行的 shell 命令）。批准绑定整份源配置的 hash，
  任何变化都回到待批准，且只能由 `user` 批准（§22.5）；
- 数据源访问一个新的主机；
- （以后）新增或修改自定义 widget 的代码。

改布局、改声明式 widget、改查询语句、改阈值，都直接生效。

### 18.5 安全模式与隔离

- Dashboard 坏了不影响任何核心界面。
- （以后）自定义 widget 跑在 sandbox iframe 里（不给 `allow-same-origin`，CSP 禁止网络），只能通过 postMessage 拿到
  它声明的数据源的数据。
- `--safe` 启动或 `capi dashboard safe-mode`：不执行任何数据源。
- `capi dashboard rollback`：回到 git 里的上一版。

### 18.6 什么时候做

范围缩小之后，它和任务系统几乎没有耦合，不必等到 M5：

- **M3 之后（约 3–4 天）**：内置 widget 里的 stat / timeseries / table / logs / markdown；数据源里的 http-json（含 Prometheus 预设）/
  command / log-tail（流式）/ captain widget；钥匙串密钥；热加载；CLI；批准流程。
- **M5**：`status`、`embed`。
- **以后**：`custom` 自定义 widget（iframe）和 dashboard-sdk。声明式 widget 先用一段时间，真不够再做；
  在 Electron 里跑 agent 写的代码是 §22 里最难守的一块。

不建议放到 M2 之前：替代旧 Captain 的主线优先。

### 18.7 风险（诚实版）

- **会滑向重写 Grafana。** 时间序列存储、告警、复杂查询编辑器都不做。重需求用 `embed` 嵌已有的 Grafana，
  或者让 Prometheus 自己存历史。daemon 只在内存里保留最近的数据点用于画图。
- **`command` 数据源是定时执行的任意 shell 命令。** 批准流程防的是 agent 改错，不是恶意（能改这个目录的 agent
  本来就有 shell，见 R10）。
- **日志量大**时 `log-tail` 流会占内存和 IPC 带宽：每个日志 widget 只保留最近 N 行（默认 5000），前端按需拉取，
  超速时丢弃并提示。
- **密钥用钥匙串**意味着只支持 macOS；以后上云（§24）要换成服务端的密钥存储。

## 19. 代码阅读（轻量，只读）

Luke 要在应用里能简单地读代码：看 git diff、看 PR diff（包括 PR 不同版本之间的对比）、在代码之间跳转。
目标是"审阅 agent 的产出够用"，**不是**做 IntelliJ / GoLand 那样的 IDE。

### 19.1 选型

| 需求 | 选择 | 理由 |
|---|---|---|
| 查看器 | **Monaco**，只读模式 | 自带 peek 定义、查找引用、迷你地图，跳转有现成的 provider 接口 |
| diff | **Monaco DiffEditor**（并排 / 行内切换） | 和查看器同一套，跳转在 diff 里也能用 |
| 语法高亮 | **Shiki**（TextMate 语法）接到 Monaco | Monaco 自带的 Monarch 高亮质量一般，Shiki 和 VS Code 一致 |
| git 数据 | daemon 里调用系统 `git` 命令 | 不引入 nodegit 这类原生模块 |
| PR 数据 | `gh` + 本地 `git fetch` PR 的 ref，然后本地 diff | 本地 diff 有完整文件上下文，跳转也能用；只用 API 的 patch 做不到 |
| 跳转（默认） | **tree-sitter**（`web-tree-sitter`，WASM，无原生模块）建符号索引 + **ripgrep** 找引用 | 零配置，任何语言有语法就能用，但是启发式 |
| 搜索 | ripgrep（`@vscode/ripgrep` 自带二进制，MIT）；#106 先用 `git grep`，见 §19.4 | 快 |

Monaco 的 bundle 不小（几 MB），在 Electron 里本地加载没有网络问题，可以接受；需要按 Electron 的 CSP 配好它的 web worker。

### 19.2 能看什么

- **文件浏览**：`git ls-files` 构成的文件树，加全文搜索（ripgrep）和按文件名模糊打开（⌘P）。
- **run 的改动**：任务详情里新增"改动"标签页，显示该 run 的 worktree 相对基线的 diff（`runs.diff_stat` 是它的摘要）。多次运行对比时可以直接 diff 两个 run 的结果。
- **PR diff**：从产物面板或任务里点开 PR，显示 PR 相对 base 的 diff。
- **PR 版本之间对比**：`code/prRevisions.ts` 监听 bus 上的 `pr.*` 事件（§14 的 `github-pr` 源产出），每次 head sha 变化就在本地仓库存一个 ref
  `refs/captain/pr/<n>/rev-<k>`（防止 force-push 后旧提交被 gc 掉）。界面上可以选"第 2 版 vs 第 3 版"，
  本质是两个 sha 之间的 `git diff`。这对"agent 按 review 意见改了什么"特别有用。
- **任意两个提交 / 分支对比**。
- **跳转**：⌘ 点击跳到定义、⇧F12 找引用、悬停看签名、大纲（文件内符号）。结果是启发式的，
  界面角落标“启发式”，不冒充精确。
- **可链接**：所有位置都可以写成 `path:line@sha` 的链接。对话、ask、wiki、agent 输出里出现的文件路径都识别成链接，点开就在查看器里定位。

### 19.3 按任务树看 diff

子任务看它自己产出的 PR diff，父任务看所有子任务合起来的整体 diff，并能按子任务筛选、定位。前提是把
"任务 ↔ 分支 / PR / commit"的对应关系定下来。

**分支模型：父任务集成分支（Luke 12/14 定）**

```
main ──●────────────────────────────────────────→
        \ base_sha（父任务批准时记录）
         captain/t_parent ──M1──────M2──────M3──→     ← 父任务的集成分支
                            ↑       ↑       ↑
              captain/t_a ──┘       │       │         ← 子任务分支，PR 指向父分支
              captain/t_b ──────────┘       │
              captain/t_c ──────────────────┘
```

- 本文里的 `captain/<task>` 指任务自己的分支。12/24 起新分支叫 `quoll/<单号>-<标题>-<id 末 4 位>`（如
  `quoll/ABC-123-latency-report-7f3a`），规则见 `git/worktrees/naming.rs`；名字建好就不变，以 worktree 记录为准，旧分支保留旧名，`captain/` 开头的照样认得。
- 顶层任务批准时，从 `main` 建集成分支 `captain/<task>`，记下 `base_sha`。
- 每个子任务从父分支切出自己的分支 `captain/<task>`，在自己的 git worktree 里跑（worker 的 `cwd` 就是它）。
  子任务的 PR 指向**父分支**，合并方式用 merge commit（或 squash，但每个子任务在父分支上留下恰好一个提交）。
- 父任务全部完成后，父分支对 `main` 开一个 PR。
- 多层树同理：中间层任务也有自己的集成分支，指向它的父分支。

实现（#104，12/16 Luke 选了提前做；`daemon/src/domains/git/worktrees.ts`、`integration.ts`）：
- 集成分支就是父任务自己的 `captain/<task>` 分支，在它的 worktree 里（leader 就在这里跑）。子任务第一次要 worktree 时，先确保父任务的 worktree 在，
  把父任务下已经 done、还没合进去的子任务合进父分支，再从父分支的 HEAD 切。所以等着别的任务的子任务一开始就有前置任务的代码。
  （12/25）子任务等的是同一棵树里别的部分的某个任务时，切之前也把那个任务的分支合进自己的父分支，不用等那一整部分做完；
  合不上就不合，worker 会被告知自己去合。有各自 PR 的任务之间不这样做，免得一个 PR 里混进别人的改动。
- 子任务变成 done 时 daemon 立刻在父 worktree 里 `git merge --no-ff`（"Merge captain/<t>: <标题>"，一个子任务一个合并提交），记 `merged_sha`。
  这是本地合并，不走 PR：子任务 PR 指向父分支那一步等 #105 再说。冲突就 `merge --abort`，父分支不动；然后（12/17 Luke：worker 遇到冲突要自己修，不是停下）把子任务从 done 退回 todo，记一条 `merge conflict:` 笔记，续上它上一个 worker 的会话（没有就新开一个），告诉它 `git merge <父分支>`、两边的改动都保留、提交、重跑检查、再交 verify；重新验证 PASS 后变 done，下一次合并就干净了。同一任务最多退回 `MAX_CONFLICT_FIXES`（2）次（数笔记，重启后也算），之后或非冲突的合并失败才发 `stuck` ask（leader 或人），同一对 HEAD 只报一次。给 worker 的消息里写明冲突归它解（角色提示里"冲突不要停"和"git merge 可以"由 #105 的 PR 154 改）。
- `task_commits`：run 变 idle 或结束时扫它任务 worktree 的 `git rev-list --first-parent --no-merges <base_sha>..HEAD`；父任务因此只记自己的提交，不记合进来的子任务。
  `capi task commits <task>` 看分支、base、merged_sha 和提交。trailer（prepare-commit-msg）没做：要改仓库配置（worktreeConfig），先不动。
- worker 自己开 PR（Luke 12/22，协议 1.40.0 `task.openPr`，`capi task pr`）：任务要求 PR 时，worker 让 daemon 推自己顶层任务的分支 `captain/<task>`
  并开草稿 PR；再跑一次就把新提交推到同一个 PR。限制写在代码里：只有这个分支、对默认分支、不强推、子任务和试验变体不行；整树通过后自动开 PR 时沿用已有的那个。
  不让 worker 直接用 `gh`：gh 是 Go 程序，在 macOS 上靠系统服务 trustd 验证书，沙箱挡住这个服务，所以报 TLS 错误；
  放开它（`enableWeakerNetworkIsolation`）会给沙箱里所有命令多开一条外传通道，不开。
- 推送或开 PR 时连不上网（域名解析不了、连接超时等），Captain 自己重试：10 秒、30 秒、1、2、5、10、10 分钟，共约半小时，都不行才出卡片。被拒绝的推送、没有权限、没登录仍然马上出卡片；用户点「再试一次」时，失败也马上出卡片（12/23）。
- 每个子任务一个 PR（Luke 12/22，协议 1.41.0，顶层任务的 `prPerSubtask`，默认关）：直接子任务各开一个草稿 PR，顶层任务自己不开。
  计划分层时（Luke 12/24），一个子任务自己也打开 `prPerSubtask` 就只是分组：它不开 PR，它下面的每个任务各开一个；别的组里的任务也能叠在它们上面。
  子任务分支从默认分支切；有 `task block` 的从它等的那个子任务的分支切，PR 叠在那个 PR 上。完成的子任务仍合进顶层任务的本地分支，
  只用来给 leader 和最后的验证看整体，不推送。两个子任务冲突时问 leader 谁先谁后，不自动把父分支合进去，否则别的子任务会混进它的 PR。
  下层 PR 合并后（看到 `pr.merged` 时，或上层子任务完成时），daemon 把默认分支合进上层分支并把 PR 改成对默认分支。合并以两个分支分开的那个提交为基准，
  所以 squash 合并也不会让下层的改动重新出现；从不改写已推送的提交，真有冲突就问 leader。
- 顶层分支对 main 的 PR 由 leader 用 `gh pr create` 开（leader 锁死后仍放行）。`config.json` 里 `git.integration: "direct"` 等于给之后开工的每棵树打开 `prPerSubtask`（2026-12-23 改；`pullRequest: "off"` 时不生效）。

**数据**

```sql
-- tasks 增加：
--   branch     TEXT  -- 'captain/t_7f3a'
--   base_sha   TEXT  -- 分支创建时的基点
--   merged_sha TEXT  -- 合并进父分支时产生的那个提交（子任务）
-- runs 增加：
--   worktree   TEXT  -- 该 run 的工作目录
--   head_sha   TEXT  -- run 结束时的 HEAD
CREATE TABLE task_commits (       -- 哪些提交属于哪个任务
  task_id TEXT NOT NULL REFERENCES tasks(id),
  sha TEXT NOT NULL, run_id TEXT REFERENCES runs(id),
  PRIMARY KEY (task_id, sha)
);
```

`task_commits` 的来源，按可靠程度：
1. **扫描**（主要）：每次 Stop 和 run 结束时，daemon 在该 run 的 worktree 里跑 `git log <base_sha>..HEAD`，把新提交记到任务上。
   不依赖 agent 配合。
2. **trailer**（补充）：worktree 里装一个 `prepare-commit-msg` hook（按 worktree 配置 `core.hooksPath`），给提交信息加
   `Captain-Task: t_…` 和 `Captain-Run: r_…`。commit 离开 worktree（被 cherry-pick、rebase）后还能认出来源。
3. **PR**：PR 的 head 分支等于任务分支，§14 的 watcher 自动把 PR 挂到任务上，并记录每个版本的 head sha（§19.2）。

**每种视图怎么算**

| 视图 | 计算方式 |
|---|---|
| 子任务，进行中 | 它的 worktree 相对 `base_sha` 的 diff，含未提交的改动 |
| 子任务，有 PR | PR diff：`git diff <父分支>...<任务分支>`；可切换 PR 版本（§19.2） |
| 子任务，已合并 | 它在父分支上留下的那个提交：`git diff M^1 M` |
| 父任务，整体 | `git diff <base_sha>...<父分支 HEAD>`：所有已合并子任务的总和 |
| 父任务，含未合并 | 整体 diff 下方再列出"尚未合并"的子任务各自的 PR diff，标成待定 |
| 父任务，按子任务筛选 | 只显示所选子任务的那个合并提交的 diff；整体视图里按文件标出改过它的子任务（取各子任务合并提交的文件列表），点击跳到那个子任务。逐 hunk 归属（blame）以后再说 |
| 冲突预警 | 被两个以上子任务改过的文件高亮，提示合并顺序可能有影响 |

整体视图的文件列表就是一棵按子任务着色的树，这和任务树视图（§3 的 React Flow 图）可以互相跳：在任务树上选中
一个节点，diff 视图就筛到它；在 diff 里点一个 hunk，任务树高亮来源节点。

**另一种模式：直接对 main**

有些仓库要求每个小改动都直接对 `main` 开 PR，不允许中间集成分支。配置 `git.integration: "direct"` 时：
- 子任务的视图不变（各自的 PR diff）。
- 父任务的"整体 diff"**无法精确算出**：子任务的提交和别人的提交交错在 `main` 上，`base..main` 会混进无关改动。
  这时父任务视图只是“各子任务 diff 依次排列”，不合成整体 diff。（之前设想的按 `task_commits` 逐个 cherry-pick
  合成近似整体 diff 删掉了：复杂、会冲突、结果又不精确。）

默认用集成分支（已定）：父任务的整体 diff 是精确的，而且大任务做完时恰好产生一个能整体 review 的 PR。代价是多一层分支、
子任务 PR 不直接进 `main`。`direct` 模式只作为个别仓库的配置项保留。

> 2026-12-23：Rust 版的 `direct` 不再是另一种分支模式，而是“每个子任务一个 PR”（`prPerSubtask`）的默认值，
> 任务树第一次建 worktree 时定下，之后改设置不影响它。原来的做法把做完的子任务留在本地分支，没有 PR 也没有提示。

### 19.4 和其他部分怎么接

- 全部经方法表（§10.1）：`code.tree`、`code.read`、`code.search`、`code.diff`、`code.prRevisions`、`code.definition`、
  `code.references`、`code.symbols`。所以 agent 也能用（`capi code diff --pr owner/repo#12 --rev 2..3 --json`），
  虽然 agent 一般直接用 shell。
- 代码位置：`daemon/src/code/`（`git.ts`、`gh.ts`、`search.ts`、`symbols/treesitter.ts`、`prRevisions.ts`），
  `ui/src/features/code/`（`CodeView.tsx`、`DiffView.tsx`、`FileTree.tsx`、`QuickOpen.tsx`、`monacoSetup.ts`、`providers.ts`）。
- 大文件和二进制：超过 1 MB 的文件默认不渲染，diff 里二进制只显示"已修改"。

实现（#106，协议 1.8.0；`daemon/src/domains/code/`）：
- 先做了 `code.diff`、`code.read`、`code.tree`、`code.search`，全部只读、`READ_ANY`。`code.prRevisions` 和跳转三件套留到 M5。
- `code.diff <task> [path]` 按 §19.3 自动选视图：有合并提交 → `merged`（`M^1..M`）；有活的 worktree → `worktree`（对它和父分支的分叉点，含未提交和未跟踪文件）；
  只剩分支 → `branch`（`父分支...任务分支`）；有开过 worktree 的子任务 → `tree`（父分支整体，每个文件标出改过它的**已合并**子任务；未合并的子任务放在
  `pending` 里各带自己的 diff；两个以上子任务改过的文件进 `overlaps`）；什么都没有 → `none`。"按子任务筛选"就是对那个子任务调 `code.diff`。
  带 `path` 时返回该文件的 patch，超过 `maxBytes`（默认 1 MB）截断；`tree` 视图下这时不再算子任务各自的 diff（`pending`/`overlaps` 为空、
  文件不标子任务），只为这一个文件，免得每取一个文件都把整棵树重算一遍（12/21）。
- 没有给任务时，`read/tree/search` 读默认分支的提交，不读 Luke 工作区里没提交的东西。
- 搜索暂用 `git grep`（`--untracked`、`-I`、默认按字面），不是 ripgrep：daemon 只许经 `git/git.ts` 起子进程，加 rg 要再开一个例外；结果里 `engine` 字段留了口子。
- 路径：拒绝绝对路径、`..`、NUL；worktree 里先 `realpath`，链接指到 worktree 外一律 `forbidden`。
- 读活的 worktree 时，把仓库配置里所有 `filter.*` 驱动用 `-c filter.X.clean=` 等关掉，再加 `--no-ext-diff --no-textconv`：agent 能写仓库配置，daemon 不能替它执行命令。

界面（#107）：TUI 是主客户端（Luke 12/16），网页只做简版。
- TUI 任务页：Links 顶上一组"改动"，是**树上选中节点**的 `code.diff`（选节点 = 筛 diff）：文件 `M path +3 −1`，`⚠` = 两个以上子任务改过；
  `⏳ 子任务 未合并`，enter 就在树上选中它；文件上 enter 弹出着色的 patch（可滚动）。树节点显示"批次 N"（列表视图和节点详情），
  关键路径上没做完的子任务方框画紫（红框已给 #103 的"要你处理"）。"证据"里的 verdict 用 #103 的逐节点行。
- 网页简版（任务详情）：缩进树（批次、关键路径）、点节点看它的改动文件、点文件看着色 patch、最小产物面板（verdict + 分支/提交）。没上 React Flow 和 Monaco。

### 19.5 不做什么

- **不编辑**。只读。需要改就点"在编辑器中打开"（调用配置里的编辑器，比如 `code -g path:line`），或者让 agent 改。
- 不做补全、重构、调试、运行/测试面板、插件市场、多根工作区。
- 不做合并冲突解决界面。
- 不在应用里往 GitHub 发 review 评论（以后可以考虑，属于外部写操作，要单独设计）。
- 不做 blame 视图（v1；以后加很便宜，`git blame --porcelain` 就够）。

### 19.6 什么时候做

- **M3**：分支模型（集成分支、worktree、`task_commits` 扫描）；子任务和父任务的 diff 视图（§19.3）、PR diff、文件查看、ripgrep 搜索。审阅 agent 产出从 M3 起就需要。
- **M5**：PR 版本之间对比、tree-sitter 跳转、大纲、路径链接识别。
- **不做 LSP**：tree-sitter + ripgrep 够审阅用；要精确跳转就“在编辑器中打开”。LSP 要按语言管理一批长寿子进程，
  而且会执行仓库代码（§22.5），对“只读审阅”不划算。

### 19.7 风险（诚实版）

- **滑向重 IDE**：每加一个"顺手"的功能都离 VS Code 更近。19.5 的边界就是为了挡这个；真需要重功能时直接跳到外部编辑器。
- **tree-sitter 跳转是启发式**：同名符号、重载、动态语言里会跳错。界面上标“启发式”，需要精确时跳到外部编辑器。
- **PR 旧版本取不到**：如果 watcher 没来得及在 force-push 前看到某个版本，那个版本就没有本地 ref；GitHub 上它可能已经不可达。
  轮询间隔 5 分钟意味着两次快速 push 之间的版本可能缺失，界面上如实显示"中间有版本未捕获"。

## 20. 内嵌浏览器（agent 和 Luke 共看一个浏览器）

Luke 12/14 提出：应用里要有一个浏览器面板，任务的 agent 也能看到、读取它的内容。典型场景：worker 改完前端，自己打开
本地 dev server 看效果、截图当证据；Luke 在同一个面板里看着它操作，必要时接管。**不改当前阶段的范围**，排在 M4 之后（§20.8）。

### 20.1 浏览器归谁：daemon，不是 Electron

| 方案 | 问题 |
|---|---|
| Electron 的 `WebContentsView` | 只在应用开着时存在，关窗 agent 就看不到浏览器，违背“关窗 agent 继续跑”；浏览器版里没法用（普通网页不能嵌任意网站，多数网站禁止 iframe） |
| **daemon 用 CDP 驱动一个独立的 Chrome（选这个）** | 浏览器不依赖界面是否开着；Electron 和浏览器版用同一种方式显示；agent 和 Luke 看到的是同一个页面 |

- daemon 通过 `playwright-core`（只用库，不用它的测试运行器）以 CDP 连接 Chrome。优先用本机已安装的 Google Chrome
  （签名过，公司电脑上通常允许），没有再下载 Chrome for Testing。不用 Luke 自己的 Chrome profile。
- Chrome 由 Supervisor 以普通子进程管理（不是 agent run），daemon 退出时一起关掉；profile 在磁盘上，登录态能保留。
- **界面怎么显示**：daemon 用 CDP 的 `Page.startScreencast` 推 JPEG 帧，界面画在 canvas 上，键盘鼠标事件经 `Input.dispatch*`
  发回去。走的是和终端一样的流式通道（§9.1 的二进制帧，新增 `browser` 类型）。所以 Electron、浏览器版都一样能看能点。
- **代价（如实）**：screencast 是图像流，比原生浏览器糊、延迟高（几十到一两百毫秒），没有原生的文本选择、拖放、文件选择框。
  看 agent 操作、偶尔点一下够用；要正经用浏览器时，按“在 Chrome 中打开”把当前 URL 交给 Luke 自己的浏览器（不带登录态）。

### 20.2 会话和隔离

- **一棵任务树一个浏览器 profile**：`~/.captain/browser/profiles/<顶层任务 id>/`。同一棵树的 leader、worker 共用登录态
  （Luke 登录一次测试账号，整棵树都能用）；不同任务树互相看不到 cookie。
- 一个 profile 同时只能被一个 Chrome 进程打开，所以同一棵树里的多个 agent 共用一个浏览器，各自开自己的标签页。
  标签页记录归属的 run，界面上按 run 显示。
- 同时运行的 Chrome 默认最多 3 个，空闲 10 分钟关闭；内存是主要成本。
- 归档任务时关掉它的浏览器、保留 profile；删除任务时删 profile（§5.9 的清理任务里加一项）。

```sql
CREATE TABLE browser_sessions (
  id TEXT PRIMARY KEY, root_task_id TEXT NOT NULL REFERENCES tasks(id),
  profile_dir TEXT NOT NULL, pid INTEGER, state TEXT NOT NULL,   -- 'running' | 'stopped'
  allow_hosts TEXT NOT NULL DEFAULT '[]'                         -- agent 可操作的主机（§20.4）
);
CREATE TABLE browser_tabs (
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL REFERENCES browser_sessions(id),
  run_id TEXT REFERENCES runs(id), url TEXT, title TEXT, opened_at TEXT NOT NULL
);
```

### 20.3 agent 接口：`capi browser`

和其他功能一样进方法表，CLI 自动生成，所有操作记进事件表（actor = run）：

```
capi browser open http://localhost:5173 --json        # 新标签页，返回 tab id
capi browser snapshot b_3 --json                       # 可访问性树的文本，每个可操作元素带 ref（e12）
capi browser screenshot b_3 --out shot.png             # 截图存到 run 的 worktree 下，agent 用 Read 工具看图
capi browser click b_3 e12
capi browser type b_3 e15 --text "hello" [--submit]
capi browser goto b_3 https://… | back | reload
capi browser console b_3 --since 0 --json              # console 日志和页面报错
capi browser evidence b_3                              # 截图 + URL 记成当前任务的证据（§5.6 artifacts）
capi browser list --json                               # 本任务树的标签页
```

- **主要靠 `snapshot`，不靠截图**：可访问性树是文本，便宜、可以按 ref 精确点击；截图给需要看布局的时候。
- 输出里的页面文本一律放进围栏、标注来源 URL（§10.5）。
- **为什么不是 MCP**：Claude Code 的 MCP 工具调用体验更自然（截图直接是图片），但 v1 的方法表还没暴露成 MCP（§16 M6）。
  先用 CLI，保持“一张方法表、一套权限、一份事件记录”。方法表做成 MCP 时，`browser.*` 自然跟着有。
- 在这个里程碑之前，agent 照样可以用 Claude Code 自带或自装的浏览器工具（比如 Playwright MCP）；区别是 Luke 看不到、
  没有按任务隔离、不进事件记录。

### 20.4 安全（接 §22）

浏览器是新的不可信输入来源，也是新的出口：

- **页面内容是不可信输入**，和 PR 评论同级（§22.4）：围栏、标来源；页面上的文字不能触发任何 Captain 动作。
- **agent 能去哪**：读（`snapshot`、`screenshot`）不限主机；**写操作**（`click`、`type`、`goto`）只允许任务的 `allow_hosts`
  （默认只有 `localhost` / `127.0.0.1` 上的端口，即 dev server）。其他主机需要 Luke 在任务上加，或者在 Needs you 里批准一次。
  防的是被注入的 agent 拿着登录态去别的网站发东西。
- **不准碰 Captain 自己**：浏览器版的端口和确认页的端口（§9.4、§22.6）对 agent 的浏览器一律屏蔽，否则 agent 可以开着
  Captain 的界面给自己点“批准”。`file://`、`chrome://`、`devtools://` 也屏蔽。
- **登录态**：只在任务自己的 profile 里，Luke 手动登录；agent 不能把钥匙串里的密钥填进页面（`type` 不接受 `{{secret:…}}`）。
  建议只登测试账号。**诚实说明**：沙箱（§22.2）上线前，同用户的 agent 能直接读 profile 目录里的 cookie 数据库，
  “按任务隔离”只防误用；沙箱要禁止 agent 读 `~/.captain/browser/`。
- **下载**：存到任务的临时目录，不自动打开。不允许安装扩展。密码自动填充、支付方式自动填充关掉。
- **接管**：Luke 在面板里点“接管”后，agent 的写操作返回退出码 5（权限不允许，`hint` 说明 Luke 正在接管），直到 Luke 交还；和终端接管一个规则（§6.2）。
  agent 在操作时面板上有明显的“agent 正在操作”标记。
  真窗口（`browser.headed`，默认）里没有“交还”按钮，所以人打开浏览器本身不算接管；要接管用 `capi browser takeover <task>`。
- **agent 怎么知道有浏览器**（12/22）：worker 的角色提示词写明 `capi browser` 的用法和边界，Captain、leader 的写明 worker 能用。

### 20.5 代码位置

- protocol：`methods/browser.ts`、`entities/browser.ts`；wire 新增 `browser` 帧类型。
- daemon：`domains/browser/`：`service.ts`、`chrome.ts`（找本机 Chrome、启动、CDP 连接）、`sessions.ts`、`screencast.ts`、
  `snapshot.ts`（可访问性树 → 带 ref 的文本）、`guards.ts`（主机白名单、屏蔽 Captain 端口、接管锁）。只有 `chrome.ts` 能启动 Chrome。
- ui：`features/browser/`：`BrowserPane`（canvas + 输入转发）、`TabStrip`、`TakeOverBar`；任务详情里多一个“浏览器”标签页。
- 黑盒测试：用一个本地静态页面和 Chrome for Testing（CI 上 headless）；验证主机白名单、Captain 端口屏蔽、接管锁、删除任务后 profile 被清理。

### 20.6 和其他部分怎么接

- **证据**：`capi browser evidence` 的截图进 `artifacts`，verifier 可以拿来判断 UI 类任务是否完成。
- **订阅**：不做“页面变化”数据源；要盯网页用 `http-json` 或 `command`（§14）。
- **Dashboard 的 `embed`** 和这里无关，仍然是 iframe（§18）。

### 20.7 风险（诚实版）

- **资源**：每个 Chrome 几百 MB，多棵树同时跑时内存吃紧；所以有并发上限和空闲关闭。
- **screencast 体验一般**：只适合“看和偶尔点”。如果 Luke 想把它当主力浏览器，这个方案不合适，到时候再考虑 Electron 里
  加一个原生视图（只在桌面版有）。
- **公司电脑**：用本机 Chrome 并以 `--remote-debugging-port` 启动，某些公司的管控会禁止远程调试端口；M0 的公司电脑检查脚本里顺带测一下。
- **提示注入面变大**：agent 会读大量网页。写操作的主机白名单是主要的止损手段，围栏只是软缓解。

### 20.8 什么时候做

**M4.5（约 1 周，M4 之后）**：daemon 端 Chrome 管理、screencast 面板、`capi browser` 全部命令、主机白名单和 Captain 端口屏蔽、
接管、证据。前提：任务详情页（M1）、权限表（M2）、沙箱（M2）都已就位。当前阶段（M0–M2）范围不变。

## 21. 模型实验：同一任务，多个模型 / effort（不在第一阶段）

“任务定义和 run 分开”（§5.2、§5.3）的直接用途：同一个任务定义用不同的模型和 effort 各跑一遍，按同一套验收标准比较，
选一个结果继续。Luke 12/14 明确：**这正是要把应用做成 AI friendly 的原因之一**，实验不只是 Luke 在界面上点，
Captain 和 leader 也要能通过 `capi` 自己发起、读结构化结果、做选择。排在 M5（§21.7），M0–M2 不做。

### 21.1 两种实验

| | 执行对比（trial） | 交叉验收 |
|---|---|---|
| 做什么 | 同一任务定义，N 个变体（模型 × effort）并行各跑一次，各自出一份改动 | 同一个 run 的结果，交给多个 verifier（不同模型）各验一次 |
| 回答的问题 | 这类任务用哪个模型、多大 effort 性价比最高 | 这次验收结论靠不靠得住 |
| 成本 | 高：N 倍执行 + N 次验收 | 低：只多几次 headless 验收 |

交叉验收很便宜，可以作为 `task.verify` 的一个选项（`--verifiers haiku,sonnet`）：结论不一致时生成一个 ask，不自动判定。
实现（#40，协议 1.3.0，和 #102 同一版）：`task.verify --verifiers haiku,sonnet`（逗号或重复写都行，不能和 `--model` 同时给）每个模型起一个 verifier，
brief 相同。全部给出结论后：结论都一样就照单个 verifier 处理（都 PASS → done；都不过 → 报最低分和每个 verifier 的理由）；
不一样就发一条 `verify_fail` ask，列出每个模型的结论和分数，任务留在 verify，不通知 worker，由 leader 或人决定。有一个没给结论 → `stuck`。

### 21.2 trial 怎么跑

- **冻结任务定义**：发起时把 brief、验收标准、父任务上下文拼好的 brief 存一份快照（带 hash），所有变体用同一份。之后改任务不影响这次比较。
  选中时如果验收标准或 brief 已经改过，trial 的结论不算数：选中的改动按新的内容重新 `task.verify`，通过才算完成。
- **同一起点**：所有变体从同一个 `base_sha` 各开一个 worktree 和分支 `captain/<task>/try-<k>`（§19.3）。
- **headless 执行**：trial 的变体默认用 `claude -p` 跑（`LaunchPlan.kind='headless'`），这样成本是准确值，还能用
  `--max-budget-usd`、`--max-turns` 封顶（§8.3）。Luke 想看过程，就打开原始事件视图；中途有问题的变体生成 ask，标明属于哪个 trial。
- **不碰外部世界**：变体不能 push、不能开 PR（pre-push hook 拒绝 `try-*` 分支，`gh pr create` 被策略拦下），订阅不投递给它们；
  也没有连接器和 config.json 里的 MCP server，连接器代理不认它们的 run token。
  只有选中的那个结果才走正常的 PR 流程。
- **同一把尺子**：每个变体结束后走完整的 `task.verify`：先跑 `verify.commands`（lint、类型、测试），再用**同一个** verifier
  模型验收。verifier 看到的是匿名的改动（不告诉它是哪个模型做的）。

```sql
CREATE TABLE trials (
  id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
  brief_snapshot TEXT NOT NULL, brief_hash TEXT NOT NULL, base_sha TEXT NOT NULL,
  variants TEXT NOT NULL,            -- JSON：[{model, effort}]
  budget_usd REAL NOT NULL,          -- 整个 trial 的预算上限
  verifier_model TEXT NOT NULL,
  state TEXT NOT NULL,               -- 'running' | 'done' | 'stopped' | 'picked'
  created_by TEXT NOT NULL, created_at TEXT NOT NULL
);
-- runs 增加：trial_id TEXT REFERENCES trials(id)，variant INTEGER
```

### 21.3 agent 接口：`capi trial`

```
capi trial start t_9c1d --variants opus:high,sonnet:high,sonnet:medium --budget 6 --json   # 返回 trial id 和预估成本
capi trial start t_9c1d --variants opus:high,sonnet:medium --dry-run   # 只估算：按历史同尺寸任务的平均成本
capi wait --any tr_4:done --timeout 90s
capi trial show tr_4 --json
capi trial pick tr_4 --variant 2 --reason "测试全过、成本最低"   # 选中的分支变成任务分支，其余清理
capi trial stop tr_4
capi trial stats --size M --since 30d --json   # 历史汇总：按 模型 × effort × 任务尺寸
```

`capi trial show --json` 的结果是**可以直接比较的结构**，agent 不用解析文本：

```json
{ "trial": "tr_4", "task": "t_9c1d", "state": "done", "budgetUsd": 6, "spentUsd": 4.12,
  "variants": [
    { "variant": 1, "model": "opus", "effort": "high", "run": "r_51",
      "outcome": "finished",                    // finished | failed | over_budget | stopped | asked
      "verify": { "commands": "pass", "verdict": "pass", "passed": 12, "total": 12 },
      "costUsd": 2.31, "durationSec": 840, "turns": 23, "asks": 0,
      "diff": { "files": 6, "insertions": 210, "deletions": 34 } },
    { "variant": 2, "model": "sonnet", "effort": "high", "run": "r_52", "outcome": "finished",
      "verify": { "commands": "pass", "verdict": "partial", "passed": 10, "total": 12 },
      "costUsd": 0.94, "durationSec": 610, "turns": 31, "asks": 1,
      "diff": { "files": 5, "insertions": 180, "deletions": 30 } }
  ] }
```

- **选哪个是显式的动作**，不自动选。Captain 或 leader 可以按规则选（比如“验收全过里最便宜的”），选择和理由记进事件表和任务日志；
  Luke 在任务详情里能看到为什么选了它，也能改选。
- 两个变体的改动可以直接 diff（§19.2），任务详情里有并排的对比表。

**界面上一键发起（Luke 12/14）**：在首页或任务树里右键一个叶子任务 → “Eval”，用默认预设直接跑，不用填表：

```json
// ~/.captain/config.json
"trials": {
  "defaultPreset": "quick",
  "presets": {
    "quick": { "variants": ["opus:high", "sonnet:high", "sonnet:medium"], "verifier": "sonnet", "budgetUsd": 5 },
    "cheap": { "variants": ["sonnet:medium", "haiku:high"], "verifier": "sonnet", "budgetUsd": 2 }
  },
  "dailyBudgetUsd": 30, "agentMaxBudgetUsd": 5
}
```

- 右键菜单里是 “Eval（quick）” 加一个子菜单列出其他预设，最后一项 “Eval…” 打开一个小面板，可以临时改变体、verifier、预算。
- 点下去之前先显示预估成本（同 `--dry-run`）；超过预设预算或当天剩余额度就不让跑。
- 预设和 CLI 共用：`capi trial start t_9c1d --preset quick`。agent 也用同一组预设，免得各自乱配。
- 有子任务的任务右键时 “Eval” 是灰的（§21.4：只对叶子做执行对比）。

### 21.4 预算和权限

- **每个 trial 必须给预算**（`--budget`，单位美元）。daemon 把预算平分成每个变体的 `--max-budget-usd`；超了的变体标 `over_budget`
  停掉，不影响其他变体。Claude 只在一轮结束时检查 `--max-budget-usd`，所以变体可能多花一轮才停；每个变体的上限不能低于 $0.10
  （12/19 实测：$0.025 的上限，sonnet 第一轮的缓存写入就花了 $0.045），花费按实际报。全局另有每天的实验预算上限（配置 `trials.dailyBudgetUsd`），用完了新的 trial 直接拒绝（退出码 7）。
- 变体数上限默认 4。
- 谁能发起：`user`；`captain`；`leader` 只能在自己的任务树里发起，且单次预算不超过配置的 `trials.agentMaxBudgetUsd`，
  超过的变成 ask 让 Luke 批准。worker 不能发起（防止递归实验）。`pick` 的权限同发起。
- 只对叶子任务做执行对比；有子任务的任务不行（组合爆炸）。

### 21.5 实验结果的积累

- 每个结束的 trial 写一条汇总进 `trial_results`（模型、effort、任务尺寸、标签、验收、成本、耗时），`capi trial stats` 按维度聚合。
- 计划期给叶子任务选默认模型时（§11），Captain 可以参考这些统计；Dashboard 的 `captain` widget 可以画出来（§18）。
- **诚实说明**：个人用的样本量很小，任务之间差异又大，这些数字是“参考”，不是统计结论。界面上显示样本数，样本少于 5 个的组合标灰。

### 21.6 和其他部分怎么接

- 清理（§5.9）：`pick` 之后，未选中变体的 worktree 立即删除，分支保留 7 天再删；同一任务之前评测留下的 worktree 也一起删，分支留着；删除任务时连 trial 一起删。
- 成本：trial 的花费单独汇总，首页 Captain 状态里显示今天的实验花费。
- 代码位置：protocol `methods/trial.ts`；core `domains/runs/trials.ts`；daemon `orchestration/trials.ts`（发起、分预算、收集结果）；
  ui `features/task-detail/TrialCompare`。

### 21.7 什么时候做

- **M3**：交叉验收（`task.verify --verifiers`），因为 verifier 和 verdicts 在 M3 才有。
- **M5（约 4–5 天）**：执行对比全部内容（trial、`capi trial`、预算、对比视图、stats）。前提是 worktree、headless run、verifier、
  diff 视图都已就位（M2–M3）。
- 风险：成本是最大的风险，所以预算是必填项而不是可选项；其次是 headless 跑出的结果和交互式 TUI 下的行为不完全一样，
  实验结论对交互式 worker 只是近似。

## 22. 安全模型

这一节集中说明 Captain 的安全前提和边界。其他章节里提到的权限、批准、租约、围栏，都以这里为准。

### 22.1 威胁模型与根因

- 所有 agent 和 Luke 是**同一个 macOS 用户**，agent 有 shell 和网络。agent 可能被提示注入（读到恶意网页、仓库内容、
  PR 评论），也可能只是犯错。
- 在这个前提下，**任何只靠"同用户进程自觉"的护栏都不是安全边界**：令牌可以从别的进程环境里读到、文件可以被改、
  钥匙串条目可以被 `security` 命令读出、git hooks 可以被删。它们防误用，不防恶意。
- 根因只有一个：**agent 和 Luke 之间没有操作系统级的隔离**。所以第一优先级是把 agent 放进沙箱（22.2）。
  沙箱上线之前，文档里所有"agent 不能做 X"都应理解为"agent 正常情况下不会做 X，做了会被记录"。

### 22.2 agent 沙箱（M2 必做）

实测结果见 `docs/spikes/M2-sandbox.md`（2026-12-15，Claude Code 2.1.347）。

- 12/24 起普通 worker 和 verifier 默认没有沙箱，见 §15 的 `agents.workerLimits`；下面说的是其他角色，和 `"sandbox"` 时的它们。
- 用 Claude Code 自带的沙箱（macOS 上基于 Seatbelt），通过每个 run 的 settings 打开。"沙箱外重试"保留
  （`allowUnsandboxedCommands: true`），但重试是一次权限请求，经 PermissionRequest hook 进 Needs you，由 Luke 决定；
  原先关掉它会让越界命令直接 EPERM、悄悄失败（Luke 12/16：越界的要问，不能静默拒）。
- agent 一律显式传 `--permission-mode`（默认 `acceptEdits`：worktree 里改文件不用问）。Claude Code 2.1.348 起交互模式
  的默认是 auto（分类器替人批），不显式传的话 agent 的请求根本到不了 Needs you。代码在 `adapters/src/claude-code/sandbox.ts`，daemon 默认打开，
  `CAPTAIN_SANDBOX=0` 只用于调试。
- 沙箱只管 Bash 命令。Read / Edit 工具不在沙箱里，所以同样的秘密文件再用权限规则（`Read(//…)`、`Edit(//…)`）禁一遍。
- 规则（已实测生效）：
  - 禁止读：`~/.captain/user.key`、钥匙串 helper、`captain.db`（含 -wal/-shm）、`runs/`、`spool/`、`logs/`、`backups/`、`secrets/`
    （DB 和每个 run 的 mcp.json 里有明文 run token，拿到 Captain 的就能冒充 Captain；Rust v2 起）；禁止编辑 `config.json`、`connectors.json`；
  - 禁止写：`~/.captain` 下除 `worktrees/` 以外的东西（`captain.db`、`runs/`、`config.json` 等）、`~/Library/LaunchAgents`、
    `~/.claude`、`~/.claude.json`、shell 的 rc 文件、`~/.gitconfig`、`~/.ssh`，仓库的 `.git/hooks` 和 `.git/config`；
  - Write/Edit 不在沙箱里跑，由 PreToolUse hook（`--keep-out`）挡：解析真实路径后，`~/.captain` 下除自己的工作目录外都拒绝，包括别的任务的 worktree（12/22）。
  - 写权限只给该 run 的 cwd（worktree）、临时目录和仓库的公共 `.git`（worktree 的 commit 写在这里）；
  - 只允许连接 daemon socket 这一个 Unix socket；看不到别的进程（`ps`、读别人的环境变量都被拒）；
  - 网络只放行白名单域名（默认 GitHub 和常用包仓库，`CAPTAIN_SANDBOX_DOMAINS` 追加）。
  - worker 和 verifier 可以在沙箱里监听、连接本机端口（Claude 的 `sandbox.network.allowLocalBinding`，仅 macOS）：M4 终验（12/17）里
    起 server 的 `node --test` 报 listen EPERM，每个 Node 服务任务都要人点允许，verifier 只能读代码。代价是它们也能连本机其他
    localhost 服务；外网仍只走白名单。leader 和 Captain 不开。
- **钥匙串挡不住**：Claude 的 Seatbelt 规则写死放行钥匙串服务，配置关不掉，自己再套一层 sandbox-exec 也不行
  （不能嵌套）。所以：
  - Captain 自己的秘密用签名 helper 写入，访问控制只信任 helper（§22.8）。agent 用 `security` 读会弹系统对话框，
    没人点“允许”就读不到（已实测）；helper 本身在沙箱里禁读，agent 借不到它。
  - 用 `security` 命令建的现有条目（Claude 的登录令牌 `Claude Code-credentials`、gh 令牌）**agent 不弹框就能读**。
    gh 令牌本来就要给 agent 用；Claude 令牌可能被偷，域名白名单只能缩小外传渠道。彻底解决要让 agent 跑在单独的
    macOS 用户下，放到 M2 之后。
- 已知副作用：agent 不能改仓库 config，`git push -u` 推得上去但记不了 upstream。
- 有了沙箱，下面这些才从"约定"变成"边界"：用户凭据（22.3）、Dashboard 目录（§18.1）、git hooks（22.5）；
  密钥（§18.3）要再加上 helper 的访问控制。

### 22.3 身份

- **`user` 只认用户凭据**：`~/.captain/user.key`（0600，沙箱里的 agent 读不到）。Electron main 进程和 Luke 自己的终端
  用它连 daemon。不存在 `--as-user` 这种只靠 flag 的提权方式。
- **沙箱上线前的过渡**：从 CLI 发起的 user 级写操作（批准计划、设置密钥、批准 command 源、`daemon *`）一律变成"待确认"，
  由 Luke 在界面里确认（Electron 的原生对话框，或浏览器版另一个 origin 上的确认页，§22.6）。
- **界面连接**也必须出示凭据：Electron 用 `user.key`，浏览器版用一次性码换来的会话 cookie（§22.6）；`hello {client:'app'}` 本身不代表任何身份。
- **`external` 默认只读**。外部会话（Luke 另开的 Claude、脚本）需要写权限时，由 Luke 发一个有范围和期限的令牌：
  `capi token create --role leader --scope t_7f3a --ttl 2h`。这样 worker 去掉环境变量只会变成只读，而不是提权。
- run 令牌防的是 agent 之间互相冒充；在沙箱上线前，它可以从进程环境里被读到，不是边界。

### 22.4 外部文本

- 外部文本（PR 评论、CI 日志、文档、接口返回）**只有来自可信来源时才会自动送进 agent**。可信 = 作者是 Luke，或在白名单里，
  或能往这个仓库推送的人（组织成员和 collaborator 可能只有读权限，要问过 GitHub 才算；问不到就不算），或白名单里的 bot。其他来源一律走 `ask_user`，
  由 Luke 决定要不要转给 agent。项目开源后任何人都能评论，这一条尤其重要。
- `spawn_run` 的 brief 只放模板和链接，不放外部正文（brief 是 agent 最信任的首条消息）。
- 模板里的摘要也不带 PR 标题之类的外部字段，必须带时经过 `fence()`（有 lint 规则检查，§4.10）。
- 围栏和"这是数据"的提示是**软缓解**，降低成功率，不是防护。
- 内嵌浏览器读到的网页同样是外部文本；它的写操作限主机、屏蔽 Captain 自己的端口，见 §20.4。

### 22.5 daemon 自己执行的东西

daemon 以 Luke 的身份运行，它在 agent 能写的目录里做的任何事都可能被利用：

- **git**：daemon 调用 git 一律带 `-c core.hooksPath=/dev/null -c core.fsmonitor=false`、`--no-ext-diff --no-textconv`，
  环境变量 `GIT_CONFIG_NOSYSTEM=1`，不读仓库里可被 agent 改的会执行代码的配置。集中在 `git/git.ts` 一处实现（§4.4）。
- **verify 命令跑在 worker 的沙箱里**：命令是人写在 config.json 里的，但 `pnpm test`、`cargo test`、`make` 执行的是 worker
  写的 package.json 脚本、build.rs、Makefile，所以不能以 daemon 的身份裸跑。macOS 上用
  `/usr/bin/sandbox-exec -p <profile> /bin/sh -c <命令>`，profile 由 `captain-adapters` 的 `seatbelt_profile` 从和 Claude
  settings 同一份路径表生成（§22.2：禁读 `user.key`、钥匙串 helper、`captain.db*`、`runs/`、`spool/`、`logs/`、`backups/`、
  `secrets/`；只能写 worktree、临时目录、仓库公共 `.git`，`.git/hooks`、`.git/config`、`~/.captain` 其余部分、shell rc、
  `~/Library/LaunchAgents`、`~/.claude` 禁写）。路径按 SBPL 字符串转义，命令只作为 argv 传，不拼进 profile。网络不限
  （worker 有网络，测试常要下载依赖、起本地服务）。环境变量只给 agent 的白名单（HOME、PATH、TMPDIR、LANG 等），
  绝不带 `CAPTAIN_*` 令牌。macOS 上找不到 `sandbox-exec` 就让 verify 失败，不退回裸跑；Linux（只用于开发和 CI）没有
  Seatbelt，只清环境并打一次警告。`CAPTAIN_SANDBOX=0` 和 agent 一样关掉沙箱，只用于调试。
- **分支租约是协作约定，不是强制**：agent 可以 `--no-verify` 或删 hook 绕过 pre-push 检查。真要强制，得让 push 凭据只在
  daemon 手里（agent 不能直接 push，只能请 daemon 代推）。v1 不做，§14.4 按约定描述。
- **Dashboard 目录**只能通过 `capi` 修改，agent 不直接写（沙箱里禁写）；daemon 在该目录做 git 操作同样带上面的参数。
- **command 数据源的批准绑定内容**：批准记录的是整份源配置（命令、参数、主机、密钥引用）的 hash，任何变化都回到待批准；
  批准只能由 `user` 做（§18.4）。
- **通知**：不拼接 `osascript -e` 字符串（一个引号就能执行 `do shell script`），用 `on run argv` 传参或 Node 的通知库。
- **LSP 会执行仓库代码**（如 rust-analyzer 跑 build.rs）。LSP 已从路线图去掉（§19）；如果以后加回来，默认只对 Luke 自己的 worktree 开。

### 22.6 Electron 与浏览器版加固

renderer 要渲染大量不可信内容（PR 评论、markdown、agent 输出、终端），而它能以 `user` 身份调用方法，所以一个 XSS 就等于 Luke 的全部权限：

- `contextIsolation: true`、`nodeIntegration: false`、`sandbox: true`；禁用 `<webview>`。
- 严格 CSP：不允许 `unsafe-inline` / `unsafe-eval`，Monaco 只额外放开 `worker-src`。
- `setWindowOpenHandler` 一律拒绝；拦截 `will-navigate`；`shell.openExternal` 只允许 https 且经过确认。
- markdown 渲染禁止原始 HTML，链接协议白名单。
- xterm：关闭 OSC 52（写剪贴板）；OSC 8 链接点击前确认。
- `embed` widget 放在独立 origin 的 sandbox iframe。
- Electron fuses：关闭 `RunAsNode`，开启 asar 完整性校验。
- **高危操作的确认在 main 进程弹原生对话框**（设置密钥、批准 command 源、批准计划、daemon 升级），不信 renderer 传来的"已确认"。

**浏览器版额外要做的**（本地 HTTP 服务是新的攻击面：任何网页都能让浏览器向 `127.0.0.1` 发请求）：
- **只监听 `127.0.0.1`**（和 `::1`），配置里填别的地址直接拒绝启动。
- **登录**：`capi open` 需要 `user` 身份（`user.key`），daemon 生成 256 位一次性码，60 秒有效、只能用一次，打开
  `http://127.0.0.1:<port>/auth?code=…`。daemon 换成会话 cookie（`HttpOnly`、`SameSite=Strict`、`Path=/`，30 天），
  然后重定向到 `/`，把码从地址栏和历史里去掉。`capi web sessions` 列出、`capi web logout` 全部吊销。没有 cookie 的请求一律 401。
- **WebSocket token（v2，Rust daemon）**：cookie 不分端口，Luke 打开 agent 在 `127.0.0.1:3000` 跑的 dev server 预览时，
  浏览器会把会话 cookie 发给它；agent 再用脚本伪造 `Host`/`Origin` 连 `/ws` 就成了 `user`。所以光有 cookie 不够：每个会话
  另有一个随机 WebSocket token（文件里只存哈希）。`/auth` 重定向到 `/#captain-ws-token=<token>`——fragment 不会发给任何
  服务器，index.html 里也没有它（有 cookie 的脚本拿得到 index.html），页面把它存进**本 origin** 的 `localStorage` 并用
  `history.replaceState` 抹掉。握手时 UI 发 `Sec-WebSocket-Protocol: captain.v1, captain-token.<token>`，daemon 要求
  cookie + 这个会话自己的 token（常数时间比较），否则 401，回显的只有 `captain.v1`。没有 token 的页面直接提示 `capi open`，
  不连接。旧版本存下的会话没有 token，需要重新 `capi open`。其他 HTTP 路由都不改状态（静态 GET；`/mcp/*` 用 bearer；
  确认页的 id 只能从 WebSocket 拿到）。
- **防 DNS rebinding**：每个 HTTP 请求和 WebSocket 握手都校验 `Host` 必须是 `127.0.0.1:<port>` 或 `localhost:<port>`。
- **防跨站**：WebSocket 握手和所有非 GET 请求校验 `Origin` 必须等于自己的 origin（浏览器不对 WebSocket 做同源限制，这一步
  不做就是 CSWSH）；不发任何 CORS 头；GET 不改状态。
- **响应头**：和 Electron 一样的严格 CSP，加 `frame-ancestors 'none'`（防点击劫持）、`X-Content-Type-Options: nosniff`、
  `Referrer-Policy: no-referrer`、`Cache-Control: no-store`。
- **高危确认**：浏览器里没有可信的 main 进程，同源的 XSS 能点任何按钮。所以高危操作（同上那几种）在浏览器版里打开 daemon
  在**另一个端口**（另一个 origin）上提供的确认页，由 daemon 自己渲染要确认的内容，页面里没有任何不可信文本可执行；
  原页面的脚本碰不到它。设置密钥在浏览器版里不提供，只能用 `capi secret set`。
- **实现现状（M2）**：`packages/daemon/src/server/web/`。默认端口 4797（`~/.captain`）/ 4798（其他 home），确认页在
  端口 +1；`CAPTAIN_WEB_PORT=off` 关掉，端口被占不影响 daemon：它出一张 Needs you 卡片，在后台一直重试，端口空出来就接上（12/22，这期间启动的 agent 没有 connector）。WebSocket 上跑的是和 Unix socket 完全一样的帧
  （`handleConnection` 抽象成 `FrameStream`），cookie 校验通过即视为 `user`。非 GET/HEAD 一律 405（没有需要 Origin 校验的
  POST）。确认流程：页面同步 `window.open` 一个空白页（保住用户手势），调 `web.confirmStart`（带上**这次调用的确切参数**）
  拿到确认页 URL，再轮询 `web.confirmStatus`；确认页无脚本、`frame-ancestors 'none'`，显示方法名、daemon 自己的方法说明和
  参数 JSON，页面传来的标题/正文放在“发起页面说”的框里并转义；POST 要求 `Origin` 等于确认页自己的 origin 且带页面里的
  一次性 token（确认页的 `Referrer-Policy` 用 `same-origin`，`no-referrer` 会让浏览器发 `Origin: null`）。“确认”变成一次性
  授权：只对**同一方法 + 同样参数**（键排序后的 JSON）的下一次调用有效，30 秒过期；没有授权时连接层把页面传来的
  `confirmed` 去掉，dispatch 照常要求确认。发布包把 `ui/dist-web` 打进 tarball 的 `ui/`。
- **诚实说明**：沙箱（§22.2）上线前，agent 能读 `user.key`，也就能自己跑 `capi open` 拿到会话，所以这些措施防的是“恶意网页”
  和“同机其他用户”，不防同用户的 agent。这和 §10.4 的结论一样。
- UI 上每个气泡和 ask 都显示来源链（哪个 run、哪个外部事件触发）；"批准"类按钮只出现在 daemon 生成的 ask 上，
  被注入的 Captain 用 `capi captain say "请批准…"` 骗不到一个真按钮。

### 22.7 权限矩阵与持久化

- 权限矩阵覆盖方法表里的**每一个**方法（含 `source`、`watch`、`dashboard`、`secret`、`wiki`、`comment`、`call`），由方法表完整性测试强制（§4.5）。
- 订阅：全局订阅（`task_id` 为空）、`until: forever`、`spawn_run` 动作只有 `user` 能建；agent 建的订阅只能挂在自己的任务上、
  随任务结束失效。UI 列出所有订阅和创建者。
- wiki：`decision` 类页面只能由 `user` 的回答生成；`capi task brief` 拼进 brief 的 agent 写的 wiki 放围栏并标作者，
  防止一次注入通过 wiki 持久化到以后所有 brief。
- 判定逻辑放在 daemon（需要查任务祖先），protocol 里只放声明式的"角色 × 范围"表（§4.6）。

### 22.8 密钥与数据外流

- 钥匙串：用 `security` 命令创建的条目默认信任 `/usr/bin/security`，同用户任何进程都能用它读出值；`security add-generic-password -w`
  还会把值放在 argv 里被 `ps` 看到。所以：写入不走 argv（一个小的 Swift helper 从 stdin 读）；条目的访问控制只信任这个签过名的
  helper。即便如此，沙箱上线前同用户进程仍能调用 helper，**这在沙箱前只防误用**。M3.5 Dashboard 之前完成。
- HTTP 数据源：关闭自动重定向（或跨主机重定向时不带任何凭据头，包括自定义的 `X-API-Key`）；禁止把密钥放进 URL query
  （会进 `last_error`、日志和事件）。
- `capi dashboard read` 会把内部 metrics / 日志交给有网络的 agent：数据源加 `agentReadable` 开关，默认关闭。
- run 日志和事件可能含密钥（agent 打印了环境变量）：导出和分享前先过密钥扫描。
- 快照默认放在仓库外（`~/.captain/snapshots/<workspace>/`），不进工作仓库，避免 tasks、wiki、计划评论进入将来要开源的仓库（Q2 相应关闭）。

### 22.9 其他

- **socket 抢占**：daemon 不在时，同用户进程可以先 bind `captaind.sock` 冒充 daemon。客户端握手时校验 daemon 出示的凭据
  （daemon 也读 `user.key` 做双向认证）。
- **hook spool 可伪造**：spool 条目带 run 令牌，回灌时校验，令牌不对的丢弃。
- **权限请求显示完整命令**，不截断，防止"前半段无害、后半段 rm"。
- **安装与升级完整性**：下载固定版本 Node 校验 SHA256；发布包离线 Ed25519 签名，install.sh 和 `capi self-update` 验签后才切换（§7.8）。
- **供应链与开源**：pnpm 默认不跑依赖的 install 脚本，只把 node-pty、better-sqlite3、electron、esbuild 列进 `onlyBuiltDependencies`；
  gitleaks 进 pre-commit 和 CI；开启 GitHub secret scanning 和 push protection；Actions 按 commit SHA 固定版本；
  不用 `pull_request_target`，fork PR 的 workflow 只有只读 token；发布的 `.app` 签名和公证（ad-hoc 签名每次构建都变，
  会影响钥匙串访问控制和 macOS 隐私授权）。

### 22.10 时间安排

| 时机 | 做什么 |
|---|---|
| M1（几乎零成本） | `external` 只读；外部文本可信来源过滤；command 源批准绑定 hash；git 加固参数；osascript 传参；快照目录移出仓库；pnpm / gitleaks / Actions 配置 |
| M2 | agent 沙箱；用户凭据和双向认证；Electron 加固清单；浏览器版的认证与 Host/Origin 校验（和浏览器版同时上线）；发布包离线签名；权限矩阵补全与订阅、wiki 的持久化限制 |
| M3.5（Dashboard 之前） | 钥匙串 helper 与访问控制；HTTP 重定向与密钥位置限制；`agentReadable` |
| M4.5（内嵌浏览器） | 主机白名单、屏蔽 Captain 端口、沙箱禁止读浏览器 profile（§20.4） |

## 23. 风险与开放问题（诚实版）

**R1 · daemon 是新的单点。** 窗口关闭不再影响 agent，但 daemon 崩溃或升级仍会打断所有 agent（除非
M0 的 `--bg` spike 成功，把 Claude 进程交给 Claude Code 自己的监管）。会话恢复能接上对话，进行中的工具
调用会丢。升级用 drain 规避，崩溃只能靠 daemon 本身稳定：重活（PLAN.md 生成、快照导出、DB 备份）放
worker_threads，所有异步回调兜底 catch，未捕获异常记录后退出让 launchd 重启。开发 Captain 自身时 daemon
会频繁重启，要习惯 drain。

**R2 · 交互式 TUI 和结构化输出二选一。** 同一个进程不能既是可接管的 TUI 又输出 stream-json。已决定：
Captain 用 headless + 聊天气泡，leader/worker 用 TUI。Captain 要接管时靠“在终端里打开”（停 headless、
`--resume` 进 pty）。两种模式交替 resume 同一会话是否稳定没有文档承诺，M0 实测；headless 长寿进程靠 stdin
持续喂消息，长时间运行的稳定性也要实测。

**R3 · 依赖 Claude Code 的接口和外观。** hooks、statusLine 有文档，但字段会演进；TUI 外观（启发式、
"是否在输入提示符"判断）没有任何承诺。缓解：解析集中在 adapter，zod 校验，解析失败降为 `guessed`
而不是崩；M0 写契约测试，升级 Claude Code 后先跑。

**R4 · headless xterm 重建屏幕不一定完美。** 个别转义序列（同步输出模式、某些 OSC）可能有偏差。
最坏情况重连后有残影，"重绘"按钮（给 pty 发一次 resize 让 TUI 自己重画）即可。

**R5 · launchd 环境和交互式 shell 不同。** PATH、locale、钥匙串访问都可能不一样。Claude Code 的登录
凭据在钥匙串里，LaunchAgent 属于用户 GUI 会话，通常能访问，M0 验证。

**R6 · "模型无关"在 v1 是未验证的。** 接口已经改成中性事件和发送动作（§8.1），但只有一个实现，第二个
adapter 来时一定还要改。别把 v1 当作已经模型无关。

**R7 · 回滚不是时光机。** 只回滚 Captain 自己的状态，不回滚代码和外部世界。

**R8 · 范围。** 加了 daemon 和完整 CLI 之后工作量不小，估计 M0–M2 约 3 周全职量才能替代旧系统。
建议 M2 之前新旧系统并行用，M2 达不到替代就停下来重新评估，而不是继续堆功能。
v0.3 又往 M2 加了 agent 沙箱、浏览器版、curl 安装和任务清理，M0–M2 现实估计是 4 周左右。如果要压缩，
先推迟“在终端里打开”，以及（公司电脑上 Electron 能用的话）浏览器版；沙箱不推迟。

**R9 · Claude Code 自身在长出重叠能力**（后台会话、agent 视图、会话间消息）。已列为 M0 决策点，不只是脚注。
长期看，Claude 专属的那部分进程管理可能越来越薄；这正是要坚持 adapter 边界的理由。

**R10 · 沙箱上线前没有安全边界。** agent 和 Luke 同一个 macOS 用户，令牌、批准、租约、围栏都只防误用。agent 沙箱定在 M2（§22.2），
其能否挡住钥匙串和进程环境要 M0 实测。

**R11 · 提示注入。** 见 §10.5。协调型 agent 读其他 agent 的输出并有权限操作它们，这个风险只能降低不能消除。

**开放问题**

- Q1：M0 的 `--bg` spike 如果成功，是否把 Claude 进程交给它？（我倾向：是，只要 attach 体验不变差。）
- （Q2 快照位置已关闭：放仓库外，§22.9。）
- Q3：旧 Captain 的任务 JSON 要不要迁移？要的话写一次性 `capi import-legacy`。

## 24. 未来方向：云端与多人（v1 不做）

Luke 提到以后整个应用可以放到云端常驻：任务树状态在云端持久化、agent 用云端的 agent、规划时和别人协作
（Google 登录、多人同时编辑计划，大概率用 Yjs 之类的 CRDT）。v1 不扩范围，但现在留几个几乎零成本的接缝：

| 接缝 | 现在的做法 |
|---|---|
| 全局唯一 id | 所有实体用带前缀的 UUIDv7（§5.1），多台机器/云端合并不冲突 |
| 谁做的 | 每条事件都记 `actor`；`user` 以后换成真实账号 id 即可 |
| 树不绑本地路径 | 任务里不存绝对路径；`cwd`、日志路径只在 `runs` 上，且相对工作区根目录解析 |
| API 与传输无关 | 方法表 + JSON 帧，不依赖 Unix socket 特性（§9.1）；以后 daemon 放到服务器后面换 WebSocket + 令牌 |
| 云端 agent | 中性 `AgentEvent`（§8.1）已经隔开了 agent 的原始格式；到时给 `LaunchPlan.kind` 加 `remote`、给 `SendAction` 加 `api`（v1 类型里不预留） |
| 计划协作 | 计划编辑已经是"一个动作一个方法"（§10.1），以后可以在方法层之上加 CRDT 同步，或把 `plans.prose` 换成 Yjs 文档 |

真正上云时还要面对的事（现在不解决）：多用户权限、终端流跨网络的延迟、云端 agent 访问本地代码仓库、
SQLite 换成服务端数据库（事件表结构可以照搬）。

### 24.1 让做 eval 变简单（Luke 12/14）

§21 的 trial 和交叉验收已经在产出 eval 需要的原料：同一任务定义、多个模型 / effort、同一把尺子的验收结果、成本和耗时。
以后可以把它整理成一个轻量的 eval 工具，而不是另起一套。

- **前提：可比性**。不同任务的结果不能直接放在一起比。要先有统一的任务类型（比如 `bugfix`、`feature`、`refactor`、`ui`，
  加上尺寸 S/M/L）和统一的评判标准（`verify.commands` 是否全过、verifier 的 passed/total、是否需要人介入、返工次数）。
  任务类型写在任务定义上，计划期就定。
- **入口**：就是 §21.3 的右键 “Eval” 和预设；eval 集只是把多次 trial 攒起来。
- **eval 集**：把选过的 trial 的冻结任务定义（brief 快照 + `base_sha` + 验收标准）收进一个 eval 集，以后新模型出来，
  一条命令重跑整个集合（`capi eval run <set> --variants …`），出一张按任务类型分组的对比表。
- **报告**：按 模型 × effort × 任务类型 × 尺寸 汇总通过率、成本、耗时，标样本数和置信区间；样本少就明说。
- **隐私（如果以后要汇总多人的数据）**：默认只收**匿名的结构化指标**（任务类型、尺寸、模型、effort、是否通过、成本、耗时、
  轮数），不收 brief、代码、diff、对话。上传是用户主动选择的（opt-in），上传前能看到要发的那份 JSON。
  不上传也能在本地完整使用。
- **现在要留的接缝**：任务定义加一个可选的 `kind` 字段（任务类型）；trial 结果写成稳定的结构（§21.3 的 JSON），
  `trial_results` 表不放任何正文。这两件事几乎零成本。
- **诚实说明**：个人仓库里的任务很难复现（依赖当时的代码状态和外部服务），eval 集里能稳定重跑的任务会比想象的少；
  真要做严肃的 eval，需要专门挑能在固定 `base_sha` 上离线跑通的任务。

## 25. Review 记录（v0.1 → v0.2）

草稿完成后，5 个 agent 各自独立读了最终版文档（不看我的结论），分别从 5 个方向 review。
大部分意见被采纳；拒绝或部分采纳的写了理由。

**1. 架构与简洁**
- M1 不是最小闭环 → 采纳：对账/恢复、护栏、dry-run、回放移到 M2。
- 状态检测两套机制（hooks + 启发式 + 心跳探活）→ 部分采纳：去掉往 agent 里打字的心跳探活，Reaper 简化为一条规则，启发式保持最小。**保留** `confidence` 字段：这是 12/14 通话里定下的，而且 starting、hook 丢失时确实需要。
- 任务状态存两份 → 采纳：只存意图，`ready/running/failed/wave` 全部派生。
- 写安全机制太多、`cmd_id` 一字两用 → 部分采纳：幂等键单独建表；回滚/回放推到 M6。**保留**幂等键：agent 等待超时后重试很常见，表很小。
- 版本协商过度 → 采纳：改为同一构建的 build hash 比对。
- 工作区数量自相矛盾 → 采纳：v1 一个 daemon 一个工作区。
- 状态机不一致、`capi prime` 一词两义、`daemon *` 不该受退出码 6 限制 → 采纳。

**2. 进程生命周期与故障**
- 对账期间 socket 未开，恢复出来的 run 的 hooks 被丢 → 采纳：先开 socket 收 hook，加 hook spool 回灌。
- 孤儿进程泄漏（脱离进程组的 dev server）→ 采纳：记录整棵进程树，无论首进程死活都清理。
- 盲目往屏幕敲键可能批准权限对话框 → 采纳：注入前确认空输入提示符，starting 加超时。
- "idle/waiting_permission 恢复无损"不成立 → 采纳。
- 崩溃计数需持久化、恢复失败无兜底 → 采纳：计数入 `meta`，安全模式，恢复失败改为新会话。
- better-sqlite3 是同步的，`BEGIN IMMEDIATE` 防不了异步竞态；`VACUUM INTO` 阻塞事件循环 → 采纳：同步事务函数 + lint，在线 backup。
- headless 快照与实时流可能错位 → 采纳：按"已解析字节序号"对齐。
- Node 无 `flock`；升级时旧 daemon 退出码 0 不会被拉起 → 采纳：socket 当锁；专用非零退出码让 launchd 拉起新版。

**3. Adapter 与 Claude Code 集成**（reviewer 对照了 code.claude.com 文档，flag 和 hook 字段都确认存在）
- Claude Code 已有后台会话监管（`claude --bg` 等），和 captaind 重叠 → 采纳为 **M0 第一天的决策点**（§8.2、Q1）。这是本轮 review 最重要的发现。
- bracketed paste 发消息最脆弱 → 采纳：优先会话消息 socket（M0 验证），paste 兜底且必须先确认屏幕状态。
- 只禁 Edit/Write 拦不住 Captain 用 Bash 写文件 → 采纳：`--tools` 白名单 + Bash 允许规则。
- 漏了 StopFailure、Interrupt、PermissionRequest、PostToolUse → 采纳；PermissionRequest 还让 permission ask 能真正批准/拒绝。
- 从 transcript 算成本脆弱 → 采纳：改用 statusLine，顺带解决上下文占用。
- `--settings` 合并 hooks 已有文档说明 → 采纳，降为简单确认。
- 接口带 Claude 形状 → 采纳：中性事件、发送动作、会话 id 可事后发现、能力分级。
- verifier 不需要 TUI → 采纳：headless + 预算封顶。

**4. UX 对齐（对照 design/）**
- 设计稿里的 leader 角色被悄悄去掉了 → 采纳：补回 `leader` 角色和 `route_to`。这是初稿的真错误。
- 上下文占用没建模 → 采纳（statusLine → `ctx_used/ctx_limit`，`meta.last_checkpoint_at`）。
- 计划散文没有归属、评论无法锚定 → 采纳：`plans` 表 + `field='plan_prose'`。
- 关键路径和 wave 没定义 → 采纳：从依赖图派生。
- 里程碑顺序让部分界面难做 → 采纳：徽标和列表版 Needs you 进 M2，逐棵树 review、PR 挂接进 M3。
- 多次运行对比/★ 选定/验收结论没建模 → 采纳：`picked_run_id`、`verdicts`、`diff_stat`。
- 回放进度条会很慢 → 采纳：运行期间存关键帧。
- Wiki 模型比界面窄 → 采纳：扩 kind、加 author/labels、通用链接表带角色、产物加 state。
- "接管时 agent 暂停"做不到 → 文案改为"自动消息已暂停"（§6.2）。

（Review 之后，Luke 决定对话坞用聊天气泡，用来过滤 Captain 和子 agent 交互的噪音。§11、§8.3、R2 随之修改。）

**5. CLI 作为 agent 控制面**
- "CLI 先读后写"让 CAS 失效 → 采纳：agent 必须显式传 version。
- 身份默认回落为 user、run 可互相冒充、外部 AI 能清空 Needs you → 采纳：run 令牌、`external` 角色、`--as-user` 显式（`--as-user` 后来在安全 review 里删掉，见下一节）。
- 提示注入、粘贴转义逃逸 → 采纳：剥控制字符、来源标注、围栏，新增 §10.5。
- `wait --timeout 10m` 会被 agent 的 Bash 工具超时杀掉 → 采纳：默认 90 秒 + cursor + `wait --any`。
- 权限表自相矛盾、asks 没有收件人、`--yes` 与用法错误共用退出码 → 采纳。
- 幂等不应复用 `cmd_id` → 采纳。
- 输出可能撑爆上下文、缺 `whoami`、语法不统一 → 采纳。
- "全自动生成"和"没有只有 UI 能做的事"说过头了 → 采纳：承认手写注解层，加"一个动作一个方法"规则和 Playwright 检查。

## 26. Review 记录（v0.2 → v0.3）

v0.2 推上 PR #1 后又做了两份 review（作为 PR review 贴在 PR 上）：SOLID / 设计原则，和安全。Luke 同意按 review 修改。
同一轮还加了 Luke 的三个新决定：curl 一行安装（§7.8）、浏览器版（§9.4）、手动归档和删除任务（§5.9）。

**SOLID review**
- adapter 边界漏了：策略和对话坞直接读 Claude 的 `last_assistant_message`、stream-json → 采纳：`AgentEvent` 加厚
  （`user_input`、`assistant_text`、`tool_call`、`turn_ended.lastMessage`），hooks 和 stream 都只进 `adapter.translate()`（§8.1）。
- 缺用例层，“启动 run”在五个地方各拼一遍 → 采纳：每个领域一个 `service.ts`，如 `runs.startRun`（§4.6）。
- `MethodDef.domain` 把 daemon 内部结构漏进 protocol → 采纳：删掉，daemon 按方法名注册 handler，测试保证一一对应。
- `isAtInputPrompt` 是可选的，但 pty 投递依赖它 → 采纳：改为必需。
- `SourceKind` 混了快照和流、`captain` 不是外部数据 → 采纳：`log-tail` 改成独立的 `StreamSource`，`captain` widget 直接读 core，
  `changeKinds` 带 schema。
- sources 直接调 code 存 PR 版本 → 采纳：`code/prRevisions` 监听 `pr.*` 事件。
- 权限矩阵和求值 → 采纳：protocol 里是声明式表，daemon 用 core 查询求值。
- 过度设计 → 采纳：删 `remote` / `api` / `signal` 变体和四值 `toolRestriction`；内置源只留 github-pr、http-json、command
  （Prometheus 变成预设，`file` 不做）；自定义 iframe widget 和 dashboard-sdk 推迟；LSP 移出路线图；逐 hunk blame 推迟；
  direct 模式的 cherry-pick 近似合成删掉。
- **拒绝**：把 adapters 并进 daemon。包边界几乎零成本，而且正是它让 lint 能强制“adapter 不碰进程”。
- **拒绝**：简化 handler / FYI 双投递、租约、claim。这是 Luke 明确要的（PR 事件同时给子任务和 leader），保留；表在 §5.8 定义，
  租约写明是协作约定而不是安全机制。
- **拒绝**：数据源只留 github-pr + command。Luke 要通用轮询，http-json 也是按主机绑定密钥的前提。

**安全 review**（全文在 PR 上）
- 根因：agent 和 Luke 是同一个 macOS 用户，没有 OS 隔离，所以令牌、角色表、Bash 规则都只能防失误 → 采纳：新增 §22 安全模型，
  agent 沙箱定为 **M2 必做**；文档里不再把护栏写成安全边界（§10.4、§11、§14.4、§18.3 都改了措辞）。
- `--as-user` 让任何进程都能自称 Luke → 采纳：删掉，`user` 只认 `~/.captain/user.key`。
- 没有令牌的外部会话能写 → 采纳：`external` 默认只读，写要 Luke 发有范围和期限的令牌。
- PR 评论能自动唤醒有 shell 的 agent → 采纳：只有可信作者的事件自动唤醒，其余变成 ask。
- command 源批准可以被改了再用 → 采纳：批准绑定配置 hash，只能 `user` 批准。
- daemon 跑 git 会执行仓库里的 hooks、fsmonitor → 采纳：daemon 的 git 调用关掉它们。
- 钥匙串、Electron XSS、快照进仓库 → 采纳：钥匙串 helper、Electron 加固清单、快照移出仓库（§22）。

**curl 安装和浏览器版**
- 两种界面都被公司电脑拦时，退到纯终端：daemon + `capi`，`capi run attach` 进 agent 终端（Luke 定，§7.8）。
- 新加的本地 HTTP 服务按安全 review 的思路处理：只监听回环、一次性登录码换 cookie、Host / Origin 校验、高危确认放另一个 origin（§22.6）。
- `curl | sh` 只靠同源的校验和不够 → 离线密钥签名，install.sh 写死公钥，用下载的 Node 验签（§7.8）。

