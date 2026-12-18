# 提案：TUI 重新规划，每个 pane 都是真 session（TUI v2）

> 状态：提案，等 Luke 拍板。2026-12-18。只是方案，不改代码。
> 起因：Luke 12/18 自己用 `capi tui` 一天后说"这样不行"，要像 herdr、cmux 那样：里面起的 session 就是真 session，
> 框框能像 tmux 一样分屏、拖动改大小，Captain 默认就是真终端。
> 这是**设计变更**：改 TECH_DESIGN §11（Captain 默认无界面 + 对话坞）和 TUI 提案 PR #88 的界面结构（固定三栏）。

## 0. 结论先说

- **你的判断是对的。** 现在的 `capi tui` 是**一个进程画出来的几个框**。agent 的那一栏确实转的是 daemon 手里真 pty 的字节，
  但 Captain 默认根本不是终端（无界面 `claude -p` + 聊天坞），布局固定三栏，不能分屏、不能开 shell、不能拖边框。
  你在 iTerm2 里点 "Split pane vertically" 开出来的那个才是真 session，但它在 Captain 外面。
- **看了三家的源码，共同点只有一条：持有 pty 的那个进程，同时持有布局和终端模拟，客户端只是薄薄一层。**
  我们正相反：daemon 持有 pty，布局和第二份终端模拟在 TUI 客户端里。今天看到的"切换后画面重复、旧帧残留"就是两份模拟对不上。
- **建议：分屏、改大小、真终端这件事交给 tmux（专用的 tmux server，不碰你自己的 tmux 配置），Captain 只做它擅长的：任务、Needs you、Captain 本身。**
  每个 pane 里跑的是真东西：Captain 的交互式 Claude、agent 的终端（`capi run attach`，原样直通，不再二次模拟）、你随手开的 shell。
  我们自己的界面（任务列表、树、Needs you）也只是其中一个 pane 里的小程序，你想拖多宽就拖多宽。
- **Captain 默认改成真终端（交互式 Claude），这是最大的一块，和选不选 tmux 无关，先做。** 代价：对话坞的过滤没了，
  agent 发给 Captain 的通知会出现在它的终端里（下面 §4 说清楚）。
- 估算：P0 验证 0.5 天 → P1 Captain 真终端 3–4 天 → P2 tmux 布局 4–5 天 → P3 收尾 2–3 天，合计约 2 周。
  **不改 protocol**（预计，P1 做的时候确认）。
- 我之前在 PR #88 里否掉 tmux 的理由（"两层 pty"）**站不住**：ssh 里跑 tmux 也是两层，这不是问题。真正的代价是多装一个 tmux，这条要你在公司电脑上确认（Q1）。

## 1. 三家是怎么做的（读源码）

都开源，但许可证不同：tmux 是 ISC，herdr 是 Apache-2.0，cmux 的 app 是 GPL-3.0+、服务端目录是 BUSL-1.1。

| | tmux | herdr | cmux |
|---|---|---|---|
| 形态 | C，终端里的多路复用器 | Rust（ratatui + crossterm），终端里的多路复用器 | Swift/AppKit 原生 macOS app |
| 谁持有 pty | 后台 server（`spawn.c`，`window.c` 里 `TIOCSWINSZ` 改尺寸） | 后台 server（`portable-pty`） | app 进程自己；退出就没了（可选 `cmux local-tmux` 才能脱离不丢） |
| 终端模拟 | server 里每个 pane 一份 grid（`screen-write.c`） | server 里每个 pane 一份 libghostty-vt（`crates/ghostty-vt`，`pane.rs`） | 每个 pane 一个 Ghostty surface（libghostty，GPU 渲染） |
| 布局 | 二叉分割树：`layout_cell`，`LAYOUT_LEFTRIGHT / TOPBOTTOM`，`layout_resize_pane`，鼠标拖边框 | 同样的 BSP 树：`layout.rs` 里 `Node::Split{direction, ratio}`，`resize_pane`、`swap_panes`，鼠标拖边框 | 原生分屏视图（⌘D / ⌘⇧D） |
| 客户端 | 薄：server 合成整屏，客户端只写到 tty | 薄：`ServerMessage::Terminal` 直接是要写到终端的字节，客户端只转发键盘鼠标 | 没有客户端，app 就是界面 |
| agent 状态 | 不知道 | 前台进程 + 读屏幕底部按 manifest 匹配，可选 hooks | hooks（`cmux hooks setup`）+ OSC 9/99/777 通知 |
| 重启后 | server 不在就全没 | 布局回来，进程没了，有 session id 的 agent 能 resume | 同 herdr；另外用 tmux 控制模式（`-CC`）把远程 tmux 窗口镜像成原生 pane |

**要点**：
1. 三家里"真 session"的意思都一样：pane 就是一个 pty，键直接进去，程序画什么你看到什么，没有人在中间翻译。
2. 布局都是同一种二叉分割树 + 比例，改大小就是改比例然后给 pty 发 `TIOCSWINSZ`。
3. 持有 pty 的进程同时持有终端模拟和布局。客户端不再模拟一遍。

## 2. Captain 现在是怎么做的，差在哪

- daemon 持有每个 agent 的 pty，还有一份 `@xterm/headless`（`runs/screen.ts`）用来给新连上的客户端发快照。
- `capi tui` 是一个进程：自己画树、列表、聊天坞；agent 那一栏（`termpane.ts`）**再开一份** `@xterm/headless`，
  把 daemon 的字节再模拟一遍，逐格画进中间那一栏。
- Captain 默认是无界面的 `claude -p` stream-json（§11），只在 `^b t` 时杀掉进程、`--resume` 成交互式（每次切换冷启动，见下）。
- 布局是写死的三栏（树+详情 | 终端 | Links），没有分割树，不能开新 pane，不能开 shell，不能改宽度。

和 tmux/herdr 比，问题出在三处：**Captain 不是终端**；**布局不是树**；**终端模拟做了两遍**。

## 3. 选项

| | A. 自己做成真多路复用器 | **B. 用 tmux 当多路复用器（建议）** | C. 建在 herdr 上 | D. 建在 cmux 上 |
|---|---|---|---|---|
| 做法 | 把 herdr 那一套搬进来：分割树、拖边框、shell pane；最好连模拟和合成都挪进 daemon，TUI 变薄客户端 | `capi tui` 起/接一个专用 tmux server（`tmux -L captain -f ~/.captain/tmux.conf`），按任务建 window 和 pane，pane 里跑 `capi …` 和 shell | herdr 的 socket API + 插件，pane 里跑 `capi …` | cmux 的 socket API，同上 |
| 分屏、拖动、键位 | 要自己写，键位模仿 tmux | 就是 tmux，你本来就会 | herdr 的（模仿 tmux） | macOS 原生 |
| 终端保真 | 自己的，JS 模拟；今天的残帧 bug 这类会一直跟着 | tmux 的，几十年的东西；agent pane 是原样直通 | libghostty，很好 | Ghostty，最好 |
| 状态来源 | 我们的 | 我们的（tmux 不知道任务，侧边栏 pane 画） | herdr 会再用屏幕猜一遍，可能和我们的打架 | cmux 的 hooks，和我们的重复 |
| 安装 | 跟着 `capi` | 要 tmux（`brew install tmux`），你旧版 Captain 就跑在 tmux 上 | herdr 二进制，公司电脑大概率被挡；项目年轻 | 要装 app；GPL/BUSL；只有 macOS |
| 工作量 | 3–4 周，而且长期维护一个终端模拟器 | ~2 周 | ~2 周 + 跟它的 API 变化 | ~2 周 + 受制于它 |

**为什么建议 B**：你要的三样（真 session、分屏、拖动改大小）tmux 现成而且做得对；我们 7000 行的 TUI 里最难、bug 最多的部分
恰好是"终端里的终端"，交给 tmux 就不用再修。我们自己的代码只剩小面板（任务列表、树、Needs you、Links），这些是确定数据，好做好测。
**B 的风险**：多一个依赖；tmux 里的 Claude Code 有几个已知要配的地方（Shift+Enter 要 `extended-keys`、鼠标滚动、真彩色），
P0 先在 Mac mini 上实测。
**附带好处**：你在 iTerm2 里用 `tmux -CC` 接这个 server，tmux 的 pane 会变成 iTerm2 原生分屏（cmux 也用同一个控制模式）。P3 试一下。

## 4. Captain 改成真终端（和 A/B 无关，先做）

现在：无界面 `claude -p`，`^b t` 杀掉再 `--resume` 成交互式（停进程最多 5+5 秒、和别的 agent 共用的启动闸门最多 15+1 秒、再冷启动）。
在终端模式下，agent 和系统发给 Captain 的消息**积压**到切回聊天才投递，聊天坞里打字也被拒。

改成：
1. **Captain 一启动就是交互式 Claude，在 pty 里**，和 worker 一样。没有切换，也就没有切换慢。启动闸门对 Captain 跳过。
2. **agent / 系统消息走 inbox socket 投进它的终端**（worker 已经这样，PR #148 那条路），不再积压。
3. **checkpoint 轮换**：现在只有无界面模式能轮换。改成：一轮结束后 `/exit`，用 `capi captain prime` 的内容作为首条输入起新会话。
4. **pane 跟着"角色"而不是 run**：`capi captain attach`（以及 `capi task attach <任务>`）在 run 换掉时自动接到新的那个，
   这样轮换、resume、重跑之后 pane 不会变成死的。客户端订阅 run 事件自己重连，不用改协议。
5. 成本和上下文：用 worker 现在的算法（transcript 里的 usage），不再靠 stream-json。

**代价（坦白说）**：
- **对话坞的过滤没了。** agent 完成、Needs you 转给 Captain 之类的通知会作为"来自另一个 Claude 会话的消息"出现在 Captain 的终端里，
  你会看到它处理这些。12/17 已经砍掉了大部分噪音（`news.ts`），剩下的就是你看得到的真实工作。
- `capi captain say` 不再是"唯一能让你看到的话"，Captain 写在终端里的你都看得到；`say` 只留作系统通知。
- 网页版的聊天坞同理改成终端视图（xterm.js 接 attach），或者先只读历史。网页版现在不是主界面，排在后面。
- TECH_DESIGN §11 本来就写了这条退路（"Captain 退回和 worker 一样的交互式终端会话"），这次是把退路变成默认。

## 5. 新的界面结构（B）

一个专用 tmux server，session 名 `captain`：
- **window 0「Home」**：左边窄 pane = 我们的侧边栏小程序（主任务 + 进度、🙋 等你、🔵 完成未看），右边 = Captain 的真终端。
  你拖中间那条边框就能改宽度，`^b %`/`^b "` 随时再分一个 shell。
- **每个打开的主任务一个 window**（`^b 1–9`，和现在一样）：一个 pane 画这棵树 + 选中节点详情；选中节点在跑的 agent 各占一个真终端 pane；
  `^b %` 开的 shell 默认 cwd 是这个任务的 worktree（plain dir 任务就是它的目录）。
- **Needs you**：侧边栏里回车 = 跳到对应任务的 window 并把那个 agent 的 pane 聚焦；权限卡片仍在树 pane 里 `y/n/r`。
- **键位**：前缀就是 tmux 的 `^b`。我们自己的动作绑成 tmux 键（`bind-key … run-shell 'capi …'`），写在 `~/.captain/tmux.conf`，
  只影响这个专用 server，你自己的 tmux 不受影响。`mouse on`：点击聚焦、拖边框、滚轮。
- **脱离/接回**：`^b d` 脱离，`capi tui` 接回。tmux server 没了（重启机器）：agent 都在 daemon 里，没丢；`capi tui` 按 daemon 的状态重建
  window 和 pane。只有你自己开的 shell 会丢，这和 herdr、cmux 一样。
- 旧的 `capi tui` 界面：P2 合并时直接删（你说可以不要）。没有 tmux 时 `capi tui` 报错并告诉你装 tmux，不留两套。

## 5.5 旧代码：重写，但不是全扔

Luke 12/18：改动会很大，前面的 code 不要也行。我的看法：**界面层重写，数据层和几块小工具留着**。
理由是 `packages/tui` 的 7100 行里，真正难写、bug 最多的是"一个进程画整个屏幕 + 终端里的终端"，这部分在 B 里整个不需要了；
剩下的数据和小算法是测过、能直接用的，扔掉只是重写一遍同样的东西。

| 文件 | 做什么 | 处理 |
|---|---|---|
| `app.ts`（2558 行）、`views.ts`（1228 行）、`ui.ts` | 整屏状态机、固定三栏布局、所有视图 | **重写**成两三个小程序（侧边栏、任务树/详情），各自只管自己那个 pane |
| `termpane.ts` | 第二份终端模拟 | **删**。agent/Captain pane 用 `capi task/captain attach`，原样直通 |
| `dock.ts`、`raw.ts` | Captain 聊天坞、原始事件视图 | **删**（Captain 变终端后没用了；`capi captain raw` CLI 保留） |
| `keys.ts`、`hits.ts` | 前缀键、鼠标命中 | 前缀交给 tmux；小程序里只留普通键和点击，**大幅精简** |
| `store.ts`、`model.ts` | 订阅 daemon、断线续上、攒批刷新、数据形状 | **保留** |
| `tree.ts`、`width.ts`、`screen.ts`、`theme.ts` | 方框树排版、CJK/emoji 宽度、格子 diff 渲染、配色 | **保留**（小程序还是要画格子） |
| `markdown.ts`、`plancomments.ts`、`planedit.ts`、`pr.ts`、`notify.ts` | plan 页、评论锚点、计划编辑键、PR 状态、通知 | **保留**，接到新的小程序上 |
| daemon `domains/captain` 里无界面那条路（stream-json、`chat.ts`、聊天轮次） | 对话坞后端 | P1 稳定一周后**删**；`captain_messages` 表留着当历史 |
| 黑盒测试 `test/blackbox/cases/tui/*`（10 个） | 按旧界面断言 | 按新界面**重写**；pty 测试工具（`pty.ts`、`pty-relay.py`）保留 |

如果选 A（自己做），能留的差不多也是这些，多出来的是要重写一个真正的多路复用器（分割树、合成、模拟挪进 daemon），
"前面的 code 不要"并不会让 A 变便宜：A 贵在多路复用器本身，不在旧代码。

## 6. 分步

每一步按项目的完成标准：Mac mini 全新安装、真 Claude、录屏、另一个 agent 核对截图。

**P0 · 验证（半天）**：Mac mini 上手搭一个 tmux server，Home 两个 pane（侧边栏占位 + `capi run attach` 接 Captain 的终端模式 run）。
看：Claude Code 在 tmux 里的 Shift+Enter、中文、emoji、鼠标滚动、真彩色、拖边框后 pty 尺寸跟着变；`tmux -CC` 在 iTerm2 里。
同时请你在公司电脑上跑一下 `which tmux`（Q1）。P0 不通过就退回选项 A。

**P1 · Captain 真终端（3–4 天）**：§4 的 1–5。daemon 侧为主；改 TECH_DESIGN §11。这一步单独就能解决"切换慢""消息积压""默认不是终端"。

**P2 · tmux 布局（4–5 天）**：`capi tui` 管理专用 tmux server；侧边栏、任务树两个小程序重写（数据层和树排版沿用，见 §5.5）；
任务 window；agent pane 用 `capi task attach --follow`；键位和鼠标配置；按 daemon 状态重建布局。黑盒测试在 CI 里装 tmux 跑。

**P3 · 收尾（2–3 天）**：Needs you 跳转和响铃（tmux `monitor-bell` + 现有 osascript）；`tmux -CC` 原生分屏；
§7 里剩下的小问题。

合计约 2 周。P1 和 P2 可以并行（两条线，P2 先用现在的终端模式 Captain 开发）。

## 7. 今天记下的全部问题，放到新方案里

| # | 问题（12/18 你自己用时看到的） | 原因（已知/猜测） | 新方案里 |
|---|---|---|---|
| 1 | 工作区 `~/repos` 不是 git 仓库，run 起不来；daemon 一直重试，堆了 9 个重复的"卡住"问题，TUI 的"等你"却显示 0；测试主任务 ⛔ 0/4 | 你的安装可能早于去重修复（PR #155），没升级；"等你"计数不一致原因未查 | **和 TUI 无关**，单独修：先升级你的安装再看是否还在，计数不一致要查 |
| 2 | 想让 Captain 默认是真终端；`^b t` 切换很慢 | 每次切换杀进程 + 冷启动 + 启动闸门 | P1：没有切换了 |
| 3 | 终端模式下 agent/系统消息积压到切回聊天才送到 | 终端模式只积压不投递 | P1：走 inbox 投进终端 |
| 4 | 左栏太窄，Claude 的状态行被截断 | 固定三栏 | P2：tmux 拖边框 |
| 5 | pane 要能像 tmux 一样改大小 | 布局不是分割树 | P2 |
| 6 | 每个 pane 都要是真 session，能自己分屏 | 同上 + Captain 不是终端 | P1 + P2 |
| 7 | 在主任务列表/树上想直接操作任务（完成、删除、整棵归档） | `m` 菜单其实有（你确认过在主任务上能用），但看不出来 | P2：侧边栏和树 pane 底部常驻一行键位提示 |
| 8 | 画面整体上移一行（键位提示跑到顶上） | 自绘渲染的问题 | P2 后侧边栏只是小程序，终端交给 tmux；小程序里再查 |
| 9 | Captain 终端 pane 切换后出现重复、旧帧 | 两份终端模拟 + 尺寸对不上 | 消失：agent/Captain pane 是原样直通，不再二次模拟 |
| 10 | 批准被拒（9 个叶子缺 brief/验收）显示成一行很长的红字，被截断 | 错误直接整句打印 | P2 树 pane 里改成列表（几个节点缺什么） |

## 8. 风险

1. **tmux 在公司电脑上装不上** → 退回 A，那就是 3–4 周而不是 2 周。P0 先确认。
2. **对话坞没了你可能会怀念过滤**：先这样用一周，真嫌吵再在侧边栏下面加一个"只看 Captain 对你说的话"的小 pane（hooks 拼出来，§11 退路里的设计）。
3. **Captain 在 pty 里更容易被对话框卡住**（信任对话框、权限）：worker 已经处理过（PR #205），Captain 同一套。
4. **轮换在交互模式下没跑过**：P1 真机验。
5. **三个界面**（TUI、网页、以后的别的）更不一致：网页版的聊天坞要跟着改，P1 先只读。
6. **CI 里要装 tmux**：GitHub 的 Ubuntu runner 可以 `apt install tmux`。

## 9. 需要你拍板

- **Q1（最重要）**：用 tmux 当多路复用器（B，建议），还是自己做（A，多 1–2 周、终端保真长期自己扛）？
  公司电脑上 `which tmux` 有没有、能不能 `brew install tmux`？
- **Q2**：Captain 默认改成真终端，接受"对话坞过滤没了、agent 通知在它终端里可见"吗？（建议接受，先用一周）
- **Q3**：你自己开的 shell pane 跟着 tmux（重启机器会丢，和 herdr/cmux 一样，建议），还是要 daemon 也替它们保活（多 2–3 天，要改协议）？
- **Q4**：旧的 `capi tui` 界面在 P2 合并时直接删（建议，按你说的不要了），还是留一个月当退路？
- **Q5**：P1 和 P2 两条线并行（建议），还是先 P1 用几天再做 P2？
- 问题 #1（工作区不是 git 仓库、等你计数不一致）和 TUI 无关，建议单开一条线先修。

参考：[tmux](https://github.com/tmux/tmux)、[herdr](https://github.com/ogulcancelik/herdr)、[cmux](https://github.com/manaflow-ai/cmux)、
[cmux README](https://raw.githubusercontent.com/manaflow-ai/cmux/main/README.md)、[herdr 深入介绍](https://flaviocopes.com/herdr.md)。
