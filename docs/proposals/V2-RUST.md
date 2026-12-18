# 提案：Captain v2，整体换成 Rust，每个 pane 都是真 session

> 状态：提案，等 Luke 拍板。2026-12-18。只是方案，不改代码。
> 起因：Luke 12/18 自己用 `capi tui` 一天后说"这样不行"。他要的效果像 herdr 和 cmux：里面起的 session 就是真 session，
> 框框能像 tmux 一样分屏、拖动改大小，Captain 默认就是真终端。
> 12/18 通话里定了：**自己做多路复用器**（不用 tmux）；**用 Rust**；**daemon 一起换**。
> 这是**设计变更**，覆盖 TECH_DESIGN §2（技术选型）、§4（代码结构）、§6（pty 归谁）、§11（Captain 无界面 + 对话坞），
> 以及 TUI 提案 PR #88 的界面结构。

## 0. 结论先说

- **现在的 `capi tui` 就是一个进程画出来的几个框。** agent 那一栏转的确实是真 pty 的字节，但 Captain 默认不是终端，
  布局写死三栏，不能分屏、不能开 shell、不能拖边框。
- **tmux、herdr、cmux 的源码只有一个共同点：持有 pty 的进程，同时持有终端模拟和布局，客户端很薄。**
  我们正相反，今天的"画面重复、旧帧残留"就是两份模拟对不上。
- **v2 架构**：一个 Rust 写的 `captaind`，**持有所有 pty**（Captain、agent、你开的 shell、面板），每个 pty 一份终端模拟，
  管布局、合成画面，也管任务、计划、调度、策略、adapter（这些逻辑照搬现在的 TS）。`capi` 是同一个 Rust 二进制：
  CLI、hooks、`capi tui` 薄客户端都在里面。**装一个文件，不再要 Node。**
- **不换的**：网页版（React，浏览器里跑，换语言没意义）；protocol v1 的线上格式；SQLite 的表结构和 `~/.captain` 的目录。
  **规格就是现有的黑盒测试**（55 个测试文件，按进程和 socket 测，不关心实现语言）和 protocol 快照（`packages/protocol/api/1.18.0.json`）。
- **顺序**：先做 mux（独立 Rust 库 + 二进制，pane 里先跑 `capi … attach`）→ 第 3 周左右你就能用上新 TUI，后台还是现在的 TS daemon；
  同时并行移植 daemon，黑盒测试对 Rust daemon 全绿 + 真机冒烟通过后再切换你的安装。
- **估算**：日历约 6–8 周（3–4 条线并行）。这期间 TS 版只修 bug 不加功能，M4.5 浏览器、M5 模型实验顺延。
- **坦白说的代价**：你不懂 Rust，换完以后除了网页版，整个系统你都读不了，只能看行为和录屏；公司电脑能不能跑一个没签名的二进制要先确认（§11 Q1）。
  这个项目之前的估算实际都提前完成（多线程并行），但真机用起来以后的长尾 bug 才是大头，重写会把一部分修过的坑再走一遍。

## 1. 三家是怎么做的（读源码）

许可证：tmux 是 ISC，herdr 是 Apache-2.0（可以参考、带署名借代码），cmux 的 app 是 GPL-3.0+、服务端目录 BUSL-1.1（只看不抄）。

| | tmux | herdr | cmux |
|---|---|---|---|
| 形态 | C，终端里的多路复用器 | Rust（ratatui + crossterm + tokio），终端里的多路复用器，约 33 万行 | Swift/AppKit 原生 macOS app |
| 谁持有 pty | 后台 server（`spawn.c`；`window.c` 里 `TIOCSWINSZ` 改尺寸） | 后台 server（`portable-pty`） | app 自己；退出就没了，除非开 `cmux local-tmux` |
| 终端模拟 | server 里每个 pane 一份 grid（`screen-write.c`） | server 里每个 pane 一份 libghostty-vt（`crates/ghostty-vt`，Zig 编译） | 每个 pane 一个 Ghostty surface |
| 布局 | 二叉分割树：`layout_cell`、`LAYOUT_LEFTRIGHT/TOPBOTTOM`、`layout_resize_pane`，鼠标拖边框 | 同样的树：`layout.rs` 里 `Node::Split{direction, ratio}`、`resize_pane`、`swap_panes`，鼠标拖边框 | 原生分屏 |
| 客户端 | 薄：server 合成整屏，客户端只写到 tty | 薄：`ServerMessage::Terminal` 就是写到终端的字节 | 没有客户端 |
| agent 状态 | 不知道 | 前台进程 + 读屏幕底部按 manifest 匹配，可选 hooks | hooks + OSC 9/99/777 |
| 重启后 | 全没 | 布局回来，进程没了，有 session id 的 agent 能 resume | 同 herdr |

真 session = pane 就是一个 pty，键直接进去，程序画什么就显示什么。布局是二叉分割树 + 比例。pty、模拟、布局在同一个进程里。

## 2. 为什么是 Rust（Go 为什么不行）

| | Rust | Go |
|---|---|---|
| 终端模拟库 | `alacritty_terminal`（Alacritty、Zed 在用，成熟）；libghostty-vt 有 Rust 绑定（herdr 在用） | charmbracelet `x/vt` 已标 Deprecated，换成 `charm.land/cvt`，都很新；libghostty 的 Go 绑定自己写着 experimental，要 cgo + Zig |
| 参考实现 | herdr、Zellij、Alacritty、WezTerm | 少 |
| 其他要用的 | SQLite（`rusqlite`，内置 SQLite 编译）、tokio、serde、JSON Schema 校验都成熟 | 也都有 |

## 3. 范围：什么换，什么不换

| 现在（TS） | 行数（不含测试） | v2 |
|---|---|---|
| `protocol`（zod 类型、方法表） | 4 200 | Rust 类型（serde），**线上格式不变**；TS 版**留着给网页版用** |
| `core`（SQLite、命令） | 5 700 | Rust（`rusqlite`），**同一个库文件、同一套迁移编号** |
| `adapters`（Claude Code 启动参数、hooks 翻译） | 1 700 | Rust，照搬 |
| `daemon`（各个 domain、supervisor、socket、网页服务） | 17 200 | Rust；pty 层换成 mux（§4），Captain 改成 pty（§5），其他照搬 |
| `cli`（`capi`、hooks 入口） | 3 800 | Rust，同一个二进制；hooks 启动从 ~70 ms 降到几 ms |
| `tui` | 7 100 | 重做：mux 合成 + Rust 面板小程序 |
| `ui`（网页版 React） | 5 700 | **不换** |
| `test/blackbox`、`test/smoke`、fake agent、fake gh | — | **不换**，它们就是规格 |

## 4. 新架构

```
你的终端（iTerm2 / Terminal.app）
   └─ capi tui ── 薄客户端：原始键鼠 → captaind，合成好的画面字节 → 终端
                    │ Unix socket（终端连接）
captaind（Rust，一个进程）
   ├─ mux：每个 pty 一份 alacritty_terminal；会话 → window → 二叉分割树 → pane；合成、diff、输入路由
   │     pty：Captain 的交互式 Claude、每个 agent、你开的 shell、面板小程序（capi panel …）
   ├─ 任务、计划、调度、策略、asks、连接器、来源轮询、git、校验（照搬 TS 的逻辑）
   ├─ protocol v1 socket（capi、hooks）+ WebSocket（网页版）
   └─ SQLite（同一个 ~/.captain/captain.db）
```

1. **一个进程持有 pty、模拟、布局**，和 tmux/herdr 一样。daemon 崩了 agent 会跟着停（和今天一样），由现有的 `--resume` 恢复流程接回。
2. **mux 写成独立的 Rust 库（crate）**：先配一个独立二进制给 §8 的里程碑 A 用，之后直接链进 Rust daemon，没有白做的工作。
3. **pane 绑定"位置"不绑定 run**：pane 是"Captain"或"任务 X 的 worker"；run 换了（轮换、resume、重跑），pane 自动换到新的 pty。
4. **面板是 pty 里的程序**（`capi panel sidebar|task|plan`），Rust + ratatui。和 shell 一样跑在 pane 里：面板崩了不影响 daemon 和 agent。
5. **布局持久化**到 `~/.captain/mux/layout.json`：脱离、daemon 重启、机器重启后布局都回来；shell 在原目录重开，agent 由 daemon resume。
6. **多个客户端**同时接同一个会话；pty 尺寸取所有在看它的客户端的最小值。
7. **网页版**的终端从 daemon 拿字节（同今天），快照来自 mux 的那唯一一份模拟。

**键位和鼠标**（照 tmux，前缀 `^b`）：`^b %` / `^b "` 左右/上下分（新 pane 默认 shell，cwd 是当前任务的 worktree 或目录）；
`^b 方向键` 切焦点；`^b ^方向键` 改大小；`^b z` 放大；`^b x` 关；`^b d` 脱离；`^b 0` Home、`^b 1–9` 主任务；`^b a` 下一件等你的事。
鼠标：点击聚焦、拖边框、滚轮回看（程序开了鼠标模式就转给它）。

**界面**：Home = 左边窄面板（主任务 + 进度、🙋 等你、🔵 完成未看）+ 右边 Captain 的真终端。主任务 window = 树/详情面板 + 在跑的 agent 终端，其余你自己分。宽度都能拖。

## 5. Captain 改成真终端

1. **一启动就是交互式 Claude，在 pty 里**，和 worker 一样。没有切换，也就不慢。启动闸门对 Captain 跳过。
2. **agent/系统消息走 inbox socket 投进它的终端**（worker 已经这样，PR #148），不积压。
3. **checkpoint 轮换**：一轮结束后 `/exit`，用 `capi captain prime` 作为首条输入起新会话；pane 跟着换。
4. **成本和上下文**：用 worker 的算法（transcript 里的 usage）。

**代价**：对话坞的过滤没了，agent 给 Captain 的通知会出现在它终端里（12/17 已砍掉大部分，`news.ts`）。`capi captain say` 只留作系统通知。
网页版的聊天坞改成终端视图或只读历史。TECH_DESIGN §11 本来写了这条退路，这次变成默认。

**建议先在 TS 里做（3–4 天）**：它是你今天最痛的问题，6–8 周太久；而且真机上跑通以后，它的行为就是 Rust 版的规格。代价是这 3–4 天的代码最终会被替换。

## 6. 兼容和规格

- **protocol v1 不破**：Rust 的方法表从 `packages/protocol/api/1.18.0.json` 生成或对照；一个测试把 Rust 的方法、参数、结果的 JSON Schema 和快照比，
  不一致就红。网页版继续用 TS 的 `protocol` 包。移植期间 protocol 冻结（只修 bug），v2 要加的方法（mux 相关）走小版本。
- **数据库**：同一个文件、同一张迁移表。Rust 的迁移从 0017 接着编号，只增不改。切换前自动备份（daily backup 已经有）。
- **`~/.captain` 目录**、`config.json`、skills、snapshots、worktrees、Claude 的 settings/hooks 文件格式都不变。hooks 里调的还是 `capi hook …`。
- **黑盒测试就是规格**：`test/blackbox/harness.ts` 里 daemon 入口和 `capi` 路径换成环境变量，同一套 55 个测试文件分别跑 TS 和 Rust；
  移植进度 = Rust 通过的数量。TUI 的 10 个黑盒测试按新界面重写。fake agent、fake gh 不变。真机冒烟测试（`test/smoke`）不变。
- **单元测试**：TS 的 vitest 单元测试随包删掉，Rust 侧 `cargo test` 重写（覆盖率门槛换成 `cargo llvm-cov`）。
- **规则**：CLAUDE.md 的检查规则换成 Rust 版：`cargo fmt`、`clippy -D warnings`、不用 `unwrap()`/`expect()` 处理外部数据、外部数据用 serde 校验、
  crate 依赖方向用 workspace 结构强制（不再需要 dependency-cruiser）。

## 7. 你现在这套安装怎么迁

1. 先把你的安装升级到 TS 最新版，确认能用（顺带处理 §9 的问题 #1）。
2. 切换：`capi` 备份数据库 → 停 TS daemon（agent 会停，Captain 能 resume）→ 装 Rust 版 `capi`（一个文件）→ 启动，它跑新迁移，
   按现有流程 resume Captain 和中断的 agent → `capi doctor`。
3. 回退：重装 TS 版 + 还原备份（Rust 的新迁移 TS 不认识，所以只能用备份，备份之后的变更会丢）。
4. 切换前在 Mac mini 上用你数据库的副本完整演练一遍。

## 8. 分步

每步完成按项目标准：Mac mini 全新安装、真 Claude、录屏、另一个 agent 核对截图。

| 线 | 内容 | 估算（单线工作量） |
|---|---|---|
| **R0 验证** | mux 雏形（shell + 真 Claude 两个 pane、分屏、拖边框、薄客户端）；Mac mini 上测中文输入/显示、emoji、Shift+Enter、真彩色、鼠标、吞吐、两个 Claude 同时刷屏的 CPU；alacritty_terminal vs libghostty-vt；`rusqlite` 打开你数据库的副本；**公司电脑跑我们编的二进制** | 2–3 天 |
| **R1 Captain 真终端（TS）** | §5 | 3–4 天 |
| **R2 mux** | 会话/window/分割树、合成和 diff、输入和前缀键、鼠标、回看/复制模式、脱离/接回、多客户端尺寸、布局持久化、通知透传 | 8–10 天 |
| **R3 面板 + 新 `capi tui`** | 侧边栏、任务树/详情、plan 页（Rust + ratatui），pane 先跑 `capi … attach --follow`；独立 mux 二进制 + 现在的 TS daemon | 5–7 天 |
| **里程碑 A** | **新 TUI 能日常用**：真 session、分屏、拖动、Captain 默认终端。日历约第 3 周 | |
| **R4 core + protocol（Rust）** | 类型、方法表对快照、SQLite 和迁移、命令层 | 5–7 天 |
| **R5 daemon（Rust）** | runs/supervisor（直接用 mux 库）、adapters、captain、asks、scheduler、plans、verify、git、sources、connectors（MCP OAuth + 本地代理）、subscriptions、policies、code、网页服务；按 domain 分几条线并行 | 15–20 天 |
| **R6 CLI + hooks（Rust）** | 方法表生成的 `capi`、hooks 入口、self-update/doctor/uninstall | 4–5 天 |
| **里程碑 B** | 黑盒 55 个文件对 Rust 全绿 + 真机冒烟通过 | |
| **R7 切换** | 你的安装迁移演练和切换（§7）、用一周、删 TS 包（留 `ui` 和 `protocol`）、发布流水线编 macOS arm64/x64 + Linux | 5–7 天 |

单线合计约 47–63 天。按这个项目的节奏（3–4 条线并行，R1/R2/R4 可以同时开工），**日历约 6–8 周**。

## 9. 今天记下的全部问题，放到新方案里

| # | 问题（12/18 你自己用时看到的） | 原因（已知/猜测） | v2 里 |
|---|---|---|---|
| 1 | 工作区 `~/repos` 不是 git 仓库，run 起不来；daemon 一直重试，堆了 9 个重复的"卡住"问题，"等你"却显示 0；测试主任务 ⛔ 0/4 | 你的安装可能早于去重修复（PR #155），没升级；计数不一致原因未查 | **和重写无关**，建议单开一条线在 TS 版上修（你在切换前还要用 6 周） |
| 2 | 想让 Captain 默认是真终端；`^b t` 切换很慢 | 每次切换杀进程 + 冷启动 + 启动闸门 | R1：没有切换了 |
| 3 | 终端模式下 agent/系统消息积压到切回聊天才送到 | 终端模式只积压不投递 | R1：走 inbox |
| 4 | 左栏太窄，Claude 的状态行被截断 | 固定三栏 | R2：拖边框 |
| 5 | pane 要能像 tmux 一样改大小 | 布局不是分割树 | R2 |
| 6 | 每个 pane 都要是真 session，能自己分屏 | 同上 + Captain 不是终端 | R1 + R2 + R3 |
| 7 | 在主任务列表/树上想直接操作任务（完成、删除、整棵归档） | `m` 菜单其实有（你确认过），但看不出来 | R3：面板底部常驻键位提示 |
| 8 | 画面整体上移一行 | 自绘整屏的问题 | R3 后整屏由 mux 合成 |
| 9 | Captain 终端切换后出现重复、旧帧 | 两份模拟 + 尺寸对不上 | 消失：只有一份模拟 |
| 10 | 批准被拒（9 个叶子缺 brief/验收）显示成一行很长的红字，被截断 | 错误整句打印 | R3：列出哪些节点缺什么 |

## 10. 风险（坦白版）

1. **你读不了 Rust**：换完后除了网页版，你都只能看行为和录屏。缓解：黑盒测试和真机冒烟是语言无关的，你能看懂它们在测什么；每步录屏。
2. **重写的回归**：TS 版在真机上踩过的坑（信任对话框、沙箱、权限、轮换、恢复、连接器断线）有一部分只记在代码里，没有黑盒测试。
   缓解：移植每个 domain 前先列出它的修复历史（git log + 项目记忆）补黑盒测试，再移植。
3. **6–8 周的功能冻结**：M4.5、M5 顺延；期间你用的 TS 版只修 bug。
4. **公司电脑可能拦没签名的二进制**：R0 先确认；拦的话要签名公证（要 Apple 开发者账号），这是你的决定。
5. **alacritty_terminal 的中文/emoji 字形簇不如 Ghostty**：R0 对比，不够就换 libghostty-vt（多一个 Zig 工具链）。
6. **连接器**（MCP OAuth、本地代理、SSE 断线重连）是 TS 里最绕的一块之一，Rust 重写容易出新问题；R5 里单独一条线，Luke 的测试 Atlassian/Slack 站点做验收。
7. **对话坞没了**：先用一周，嫌吵再加"只看 Captain 对你说的话"的小面板。
8. **过渡期两套实现**：黑盒测试双跑，CI 时间变长；切换完立刻删 TS 版。

## 11. 需要你拍板

已定（12/18 通话）：自己做多路复用器；Rust；daemon 一起换。

- **Q1**：公司电脑上能不能跑一个我们自己编、没签名的二进制？R0 时给你一个小测试程序，你跑一下就知道。
- **Q2**：重写期间 TS 版只修 bug，M4.5 浏览器和 M5 模型实验顺延 6–8 周，可以吗？
- **Q3**：Captain 真终端先在 TS 里做（建议，3–4 天，你马上能用），还是等 Rust 版？
- **Q4**：网页版保持 React/TS 不换（建议）？
- **Q5**：先出里程碑 A（新 TUI，后台还是 TS daemon，第 3 周左右能用）再切 daemon（建议），还是 daemon 和 TUI 一起切？
- 问题 #1（工作区不是 git 仓库、等你计数不一致）建议单开一条线先在 TS 版上修。

参考：[tmux](https://github.com/tmux/tmux)、[herdr](https://github.com/ogulcancelik/herdr)、[cmux](https://github.com/manaflow-ai/cmux)、
[cmux README](https://raw.githubusercontent.com/manaflow-ai/cmux/main/README.md)、[herdr 深入介绍](https://flaviocopes.com/herdr.md)、
[charmbracelet/x](https://github.com/charmbracelet/x)、[go-libghostty](https://pkg.go.dev/go.mitchellh.com/libghostty)、
[libghostty-vt Rust 绑定](https://docs.rs/libghostty-vt/latest/)。
