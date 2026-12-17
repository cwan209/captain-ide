# 提案：Captain 的 herdr 风格 TUI（`capi tui`）

> 状态：提案，等 Luke 拍板。2026-12-15 初稿，2026-12-16 按画布定稿同步。只是方案，没有实现代码。
> 这是**设计变更**：TECH_DESIGN §1 / §7.8 写的是"v1 不做全屏 TUI，只有 `capi` + `capi run attach`"。

## 0. 结论先说

- **建议做，分三步。** T1（约 6–7 天）就要有能用的 Home 和任务页，任务页里嵌**真终端**（agent 的 pty，不是壳）。
  T2 补 Links 动作和 plan 页（plan 部分要等 M4 后端），T3 补鼠标和细节。先在公司电脑上用起来，再定后面的。
- **界面以画布为准**：https://claude.ai/artifact/LQqj2hLpBhvQgF88ZRdKx1 （§3 有文字版）。
- **自己做多路复用，不建在 tmux 或 herdr 之上。** pty 已经在 daemon 手里，再套一层 tmux/herdr 等于两个"持有终端的
  服务"叠在一起，状态也要算两遍。
- **选型：Ink（React for CLI）+ `@xterm/headless`，纯 JS。** 不选 OpenTUI（要原生模块 + Node 26 实验 FFI），
  不选 blessed（没人维护）。
- **坦白说：TUI 修不了你上次遇到的"Captain 不回复、看不到它在干嘛"。** 那是可靠性和可见性问题，归"真机冒烟测试"那条线。
  TUI 解决的是另一件事：公司电脑上 Electron 没签名、浏览器有管控扩展，而终端一定能用，而且你本来就是从 herdr 过来的。
- TUI 本身**不用改 protocol v1**。plan 页、Wiki、证据重验要等 M3/M4 按原计划加的方法（§5）。

## 1. herdr 是什么（调研结果）

- **不是基于 tmux。** 它是一个独立的 Rust 二进制，自己就是终端多路复用器：后台 server 持有每个 pane 的 pty，
  前台 client 跑在你现有的终端（iTerm2、Kitty 等）里，两者走本地 Unix socket；关掉 client 或 SSH 断了，pane 继续跑，
  再敲 `herdr` 就接回来。键位**模仿** tmux（前缀 `Ctrl+b`），但没有用 tmux。
- **概念**：session（后台 server 的命名空间）→ workspace（一个项目/仓库/任务，侧边栏按 workspace 汇总 agent 状态）
  → tab（一种布局）→ pane（真实终端，可左右/上下分屏）。
- **布局**：左边 Spaces 侧边栏（workspace 列表）+ 左下 agent 列表 + 中间/右边 pane 区 + 底部一行快捷键提示。鼠标优先：点击聚焦、拖分隔线、右键菜单。
- **三种输入模式**：terminal（键都给当前 pane）、prefix（按前缀后下一个键给 herdr）、navigate（持续的导航模式）。
  `prefix v` 右分屏、`prefix -` 下分屏、`prefix c` 新 tab、`prefix q` 脱离、`prefix ?` 显示全部键位。
- **agent 状态**：`working / blocked / idle / unknown`。来源是"进程是谁 + 屏幕识别 + 可选集成（hooks/插件）"，
  对 Claude Code **主要靠屏幕识别**（读终端画面、OSC 标题，按 agent 的规则文件匹配权限弹窗等）。后台 pane 状态变化可以响铃/系统通知。
- **可编程**：CLI 和 socket API（建 pane、读 agent 输出、等另一个 agent 真正卡住）。
- 重启后恢复布局、对支持的 agent 恢复会话，但原进程不保留。

参考：[herdr GitHub](https://github.com/ogulcancelik/herdr)、[Better Stack 指南](https://betterstack.com/community/guides/ai/herdr-ai-agent/)、
[agent 检测文档](https://www.greptile.com/grepository/herdrdev/herdr/docs/agent-integrations)、[herdr agent guide](https://herdr.dev/agent-guide.md)。

**和 Captain 比**：herdr 的单位是"终端"，Captain 的单位是"任务"。herdr 用屏幕猜状态；Captain 已经有确定的状态
（hooks、stream-json、asks 表）。所以要抄的是 herdr 的**交互手感**（侧边栏汇总 + 分屏 + 前缀键 + 脱离不丢），
不是它的数据模型。

## 2. 概念对照

| herdr | Captain TUI | 备注 |
|---|---|---|
| workspace（侧边栏，汇总状态） | 主任务（Home 右上的列表，带进度条和徽标） | 只列顶层，子任务的问题/失败汇总成徽标 |
| 侧边栏的 agent 列表 | **不做**。界面上不出现 run，也不出现任何 id | "agent 是临时的，任务才是单位"；节点写任务名 + 角色 |
| pane | 选中节点那个 run 的真终端 | |
| tab / window | 每个主任务 = tmux 的 window，`^b 1–9` 跳 | |
| blocked 状态 | Needs you（asks），直接在任务页里回答 | 我们的是确定的，不用猜屏幕 |
| detach / reattach | 本来就有：daemon 持有一切，TUI 只是又一个客户端 | 和网页、Electron 同时开也行 |
| 后台状态变化通知 | 终端响铃 + OSC 9 通知；daemon 的 macOS 通知照旧 | |

## 3. 界面（12/16 画布定稿）

画布：https://claude.ai/artifact/LQqj2hLpBhvQgF88ZRdKx1 。6 张板：Home、任务页（tab 1）、plan（tab 2）、
两个变体（树的竖排列表、`^b z` 放大终端）、plan 源码视图、键位表。下面是文字版，细节以画布为准。

**共同规则**
- **没有侧边栏**，也没有 herdr 那样的常驻 agent 列表。
- **树只有一种画法：方框树**（每个节点一个带边框的方块 + 连线，依赖用 `⇠` 文字）。Home、任务页、plan 里都是它。
  `v` 切换成竖排缩进列表（同一棵树，窄屏好用）。
- 状态用 emoji（🔄 在做、💤 agent 停在提示符等输入、🙋 等你、✅ 完成、❌ 失败、⏸ 没开始、🔵 完成但你还没看过——借 herdr 的 done）。
- 界面上不出现 run id / task id。

**Home（`^b 0`，全局只有这一屏）**

```
┌ 🙋 等你 (2) ─────────────────────┐ ┌ 主任务 ──────────────────────────────────────────────────┐
│ ▸ 修登录重试 · worker 想跑 rm -rf │ │ ▸ 🔄 修登录重试      ████████░░░░ 2/5  🙋1               │
│   接 Jira · leader 问选 A 还是 B │ │   🔄 导入 wiki       ██░░░░░░░░░░ 0/3                    │
│   enter 进详情                   │ │   ✅ cap 改名 capi    ████████████ 5/5                    │
├ captain 🔄 ctx 41% ─────────────┤ ├ 修登录重试 的树 ───────────────────────┬ Links ─────────────┤
│ you  PR 12 为什么红了             │ │ ┌─────────┐   ┌──────────────┐        │ PR                 │
│ cap  e2e 在 macOS 超时，         │ │ │🔄 修登录 │──┬│✅ 复现 bug    │        │ ▸ #12 重试逻辑  ❌ CI│
│      已让 worker 去修             │ │ │  leader │  ││  worker      │        │   u 更新 f 修 o 开 │
│                                  │ │ └─────────┘  │└──────────────┘        │ 证据               │
│                                  │ │              │┌──────────────┐        │   重试测试截图  ✅  │
│                                  │ │              └│🔄 改重试逻辑  │        │ 计划               │
│                                  │ │               │ > 记得加 jitter_│      │   PLAN.md     草稿 │
│ > _                              │ │               └──────────────┘        │                    │
└──────────────────────────────────┘ └────────────────────────────────────────┴────────────────────┘
```

- 左上 Needs you，`enter` 直接进那个任务的页面并选中提问的节点（**没有弹窗**）。
- 左下 Captain 聊天，**只有 Home 有**；状态在聊天框标题里。
- 右边：主任务列表（进度条）→ 选中任务的方框树 → 最右 Links。
- **给某个任务发消息**：在树上选中节点按 `i`，输入行直接出现在节点方框里。消息走 Captain（`captain.send` + 任务上下文），
  由 Captain 转给对应 agent，回复出现在 Captain 聊天里。

**任务页 tab 1「任务」（`^b 1–9` 或从 Home `enter`）**

顶栏：`home › 🔄 修登录重试 · ████░░ 2/5 · 1 任务 2 plan · 🙋 2 等你 ^b a · captain 🔄 ^b C`

三栏：
1. 左：紧凑的方框树 + 选中节点的详情（名字/角色/模型、brief、Needs you 卡片、完成条件）。
2. 中：选中节点那个 run 的**真终端**，占满高度。能直接打字、斜杠命令、Esc。
3. 右：这个任务的 Links。

Needs you 卡片：`needs you 1/2 · ] 下一件`，`y` 允许 / `n` 拒绝并说明 / `r` 转给 leader。
计划审批（`plan_review`，12/17）：草稿树任一节点上显示同一张卡片，`y` 批准整棵树、`n` 写备注打回给 Captain、`x` 不处理；
卡片写出草稿有几个任务、哪些叶子缺 brief / 完成条件（批准会被拒的）。没有卡片的草稿（`^b c` 建的）在任务页 `y` 按两次批准；
草稿还不能跑：节点菜单里没有启动 run、标为完成、验收，`t` 也会拒绝。完整的 plan 页（评论等）仍是 M4。

**任务页 tab 2「plan」**

- 左边 PLAN.md，**默认渲染视图**（类似 glow：标题、列表、链接、代码块排好版），`s` 切源码视图改内容和精确选文字。
- 右边计划树（同样的方框树，带 size/模型/批次等计划期信息，不显示运行状态）+ 节点菜单。
- 评论：md 里选中文字按 `c`；树节点上按 `c`（节点显示 💬N）。都存在 `PLAN.comments.json` 侧车文件：
  md 评论按引用文字定位，树评论按节点 id 定位；节点删了，评论标为 orphaned 不丢。两种视图共用同一份评论。
- 图：ASCII 图原样显示，可以 `v` 选中一段再 `c`；mermaid 按 `m` 转 ASCII（只支持 flowchart / sequence，工具待定），
  否则显示源码或 `^b B` 在浏览器看；图片在 iTerm2 / Kitty / WezTerm / Ghostty 里内联显示，Terminal.app 显示占位、`o` 打开；
  图片只能整张评论。建议 leader 的提示词里要求优先画 ASCII 图。

**Links 面板（Home 和任务页共用）**

一行一个链接，状态在右边；分组 PR / 证据 / Wiki / 计划。选中的那一行展开动作：

| 类型 | 动作 |
|---|---|
| PR | `u` 更新状态、`f` 让 agent 修、`o` 浏览器打开、`r` 标 ready（**没有 merge**） |
| 证据 | `enter` 看、`t` 重新验证 |
| Wiki | `enter` 看、`e` 编辑 |
| 计划 | `p` 进 plan 页、`e` 编辑 |

**鼠标**：T1 只做键盘；T3 加点击、滚轮、右键菜单（SGR 1006 鼠标协议）；不做拖拽。

## 4. 键位（照 tmux）

- 前缀 `Ctrl+b`。session = 工作区，**window = 一个主任务**，pane = 真终端。
- 跳转：`^b 0` Home、`^b 1–9` 任务、`^b n/p` 下/上个任务、`^b a` 下一件 Needs you、`^b C` Captain 聊天（回 Home 并聚焦输入框）。
- tmux 原样：`^b d` 脱离、`^b c` 新任务（草稿，加子任务或让 Captain 拆，`y` 批准后才跑）、`^b ,` 改名、`^b &` 归档、`^b z` 放大终端、`^b [` 翻屏、`^b :` 命令行（敲 capi 命令）、`^b ?` 帮助。
- 其他：`^b B` 浏览器开当前页。
- 不在终端里时的单键：`j/k/h/l` 在树上移动、`enter` 进入、`i` 给节点发消息、`v` 切树的画法、`c` 评论、`s` 切 plan 源码、
  `m` mermaid 转 ASCII、`]` 下一件、`y/n/r` 回答权限、Links 上的 `u/f/o/r/t/e/p`。
- 在终端里：除了 `^b` 开头的，所有键都给 claude。已知冲突：Claude Code 自己用 `Ctrl+b`，所以 `^b ^b` 透传；
  如果在 tmux 里跑 `capi tui`，得改其中一个的前缀。

## 5. 和 daemon / protocol v1 对接

TUI 是第四个客户端（Electron、网页、`capi` 之后），走同一个 Unix socket、同一套帧。

| 需要的东西 | 用什么 | 现在有没有 |
|---|---|---|
| 主任务、进度、徽标、树 | `task.tree`，`sub` 订阅 `task.*` / `run.*` / `ask.*` 增量刷新 | 有 |
| Needs you | `ask.list`、`ask.answer` / `ask.decide` / `ask.route` | 有 |
| Captain 聊天、给节点发消息 | `captain.status`、`captain.history`、`captain.send`，事件 `captain.message_added` | 有 |
| 节点详情 | `task.get`、`run.list`、`run.get` | 有 |
| 真终端 | 终端连接：`attach {runId, cols, rows}` → snapshot / output / input / resize 二进制帧 | 有 |
| PR 链接、`u` 更新 | `source.item` / `source.poll`（github-pr 源） | 有 |
| PR `f` 让 agent 修 | T2 先走 `captain.send`（带任务和 PR），Captain 派人；以后要不要专门的方法再看 | 不用新方法 |
| PR `r` 标 ready | 同上走 Captain，或本地调 `gh pr ready` | 待定（Q5） |
| 证据列表 | `task.log`（kind = evidence） | 有 |
| 证据 `t` 重验、Wiki、计划、计划评论 | M3/M4 要加的方法（verdict、wiki、artifact、plan、comment，id 前缀已经在 v1 里预留） | **没有**，等 M3/M4 |

几个需要说清楚的点：

1. **TUI 本身不需要改协议。** Links 里的证据重验、Wiki、plan 页要等 M3/M4 的后端；那些方法是按原计划加的（v1 允许新增），
   不是为 TUI 加的。在那之前，plan 页和对应的 Links 分组不出现。
2. **`capi run attach` 目前没实现**（§7.8 设计了，代码里搜不到）。T1 顺手做了，作为嵌入终端出问题时的全屏退路。
3. **pty 尺寸只有一个**：daemon 现在是"最后一个 attach 或 resize 的客户端说了算"。任务页的终端只占中间一栏，
   agent 的 pty 会按这个尺寸缩；同时开着网页版，网页里的终端也跟着变。要么接受（谁在看谁说了算），
   要么 daemon 改成"取所有客户端的最小值"（tmux 的做法）。后者只是 daemon 内部行为，不改协议。
4. **认证**：和 `capi` 一样靠 socket 文件权限，身份是 `user`。
5. **订阅断线**：重连时带 `sinceSeq` 续上，和网页版一样。

## 6. 自己做多路复用，还是建在 tmux / herdr 之上

| | A. 自己做（建议） | B. 建在 tmux 上 | C. 建在 herdr 上 |
|---|---|---|---|
| 做法 | `capi tui` 一个进程画所有面板，run 终端从 daemon 拿字节 | 脚本建 tmux 布局，每个 pane 跑 `capi run attach` / 小面板命令 | herdr 布局 + 插件，pane 里跑 `capi …` |
| pty 归谁 | 只有 daemon | daemon 一层 + tmux 一层（每个 agent 两个 pty） | daemon 一层 + herdr 一层 |
| 状态 | 用我们确定的状态 | tmux 不知道任务；状态只能靠我们自己画 | herdr 会再用屏幕识别猜一遍，可能和我们的不一致 |
| 安装 | 跟着 `capi` 走，纯 JS | macOS 默认没有 tmux，要 brew | herdr 二进制从 herdr.dev / GitHub 下，公司电脑大概率被挡 |
| 工作量 | 最多 | 最少（~2 天） | 少（~2–3 天）+ 学它的插件 API |
| 关窗不丢 | daemon 已经保证 | tmux 也保证（重复了） | herdr 也保证（重复了） |

B 和 C 的根本问题是：**持有终端、脱离不丢这件事 daemon 已经做了**，再叠一个多路复用器只是借它的分屏和键位，
代价是两层 pty、两套"谁活着"的真相、公司电脑多装一个东西。所以选 A。
B 可以作为**今天就能用的零成本过渡**：你自己在 tmux 里开几个 pane 跑 `capi captain …` 和（做完后的）`capi run attach`，不用我们写代码。

## 7. 技术选型

| 选项 | 结论 | 理由 |
|---|---|---|
| **Ink**（React 渲染到终端，Yoga 排版） | **选** | 纯 JS，Node 22 就能跑；React 写法和 `ui` 一致（但不共用组件，`ui` 是 DOM）；Claude Code 自己的界面也是在 Ink 路线上做的 |
| OpenTUI（Zig 内核 + React/Solid） | 不选 | Node 上要 26.4+ 且 `--experimental-ffi`，按平台带原生包；违背"capi 不带原生模块"，公司电脑风险大 |
| blessed / neo-blessed | 不选 | 多年没人维护，TS 类型差 |
| 自己写 cell 网格 + diff 渲染 | 备选 | 如果 Ink 刷嵌入终端时太慢或闪，终端 pane 这一块绕开 Ink 自己画 |
| 终端模拟 | `@xterm/headless` | daemon 已经在用（`runs/screen.ts`），纯 JS，同一个解析器两头一致 |

**包结构**（要改 §4.1 的依赖表，你点头才动）：新包 `packages/tui`，可依赖 `protocol` 和 `cli`（复用 `cli` 的 socket 客户端，
不再抄一份），外加 `ink`、`react`、`@xterm/headless`。单独 esbuild 打包成 `dist/capi-tui.mjs`；`capi tui` 时才动态加载，
**不影响 `capi` 的 ~70ms 冷启动**。dependency-cruiser 加一行规则，不加例外。

## 8. 和网页版、Electron 的取舍

- **TUI 只做日常驾驶**：看任务、和 Captain 说话、回答 Needs you、进 agent 终端、起/停 run。
- **留给网页版**：任务树图、计划评审和行内评论、diff/代码阅读、Dashboard、内嵌浏览器。终端里做这些得不偿失。
- **不砍网页版**。如果公司电脑上 TUI 用顺了，我建议**降低 Electron 的优先级**（签名、公证本来就难），网页版保留做"看图"的那一面。
  这一条也是你的决定，这里只是建议。
- 风险：三个界面要保持行为一致。缓解：所有操作都走同一张方法表，TUI 只是不同的画法；黑盒测试按方法测，不按界面测。

## 9. 分步交付与工作量

估算按这个项目前面各条线的实际速度（agent 写、CI 验、Mac mini 真机冒烟），日历时间，不含你 review 的等待。
每一步的完成都按真机冒烟的标准算（Mac mini 全新安装 + 真 Claude，每步截终端屏，另一个 agent 核对截图）。

**T1 · 能日常用（约 6–7 天）**
- `capi tui` 的 Home：Needs you、Captain 聊天、主任务 + 进度条、方框树（含 `v` 竖排）、Links（只读：PR 状态、证据列表）。
- 任务页 tab 1：紧凑树 + 节点详情、**嵌入的真终端**（客户端 `@xterm/headless` 模拟 + 画进中间一栏，键直通 agent）、
  Needs you 卡片（`y/n/r`、`]`）、`i` 给节点发消息（经 Captain）。
- 键位：前缀、`^b 0–9`、`^b a`、`^b C`、`^b z`、`^b d`。
- `capi run attach`（全屏直通）作为退路。
- CJK 宽字符、emoji、光标在"终端里的终端"里要专门测（你会打中文）。
- 测试：黑盒里用 node-pty 起 `capi tui` + fake agent，用 `@xterm/headless` 读屏断言。
- Demo：终端录屏视频（Xvfb + xterm + ffmpeg，沿用现有录制脚本）。

**T2 · Links 动作和 plan 页（约 4–5 天，部分要等 M3/M4）**
- PR：`u` 更新、`o` 打开、`f` 让 agent 修（经 Captain）、`r` 标 ready。
- daemon 的多客户端 pty 尺寸策略（§5 第 3 点）。
- plan 页：md 渲染视图 / 源码视图、计划树、md 和树节点评论、ASCII 图评论、图片内联、mermaid 转 ASCII。
  **依赖 M4 的计划后端**（PLAN.tree.json、PLAN.comments.json 的读写方法），它先做出来这块才能动。
- 证据 `t` 重验、Wiki：依赖 M3。

**T3 · 补全（约 3 天）**
- 鼠标：点击聚焦/选节点、滚轮、右键菜单。
- 后台状态变化通知（响铃 + OSC 9）、🔵 "完成未看"、键位和主题配置、`^b ?` 帮助、`^b :` 命令行。

  T3 已做（2026-12-16）：鼠标（左键聚焦/选中、双击进入、右键节点菜单、滚轮移动选择或回看终端）；
  通知（任务完成/失败、新的等你 → BEL + OSC 9，Terminal.app 不认 OSC 9，改用 osascript 弹系统通知；`config.json` 里 `tui.notify` = `all`|`bell`|`off`，默认 `all`）；
  🔵 完成未看；`^b c` 新主任务、`^b ,` 改名、`^b &` 连按两次归档、`^b [` 回看终端、`^b :` 在进程内跑 capi 命令、
  `^b B` 在浏览器打开同一页。**没做**：键位和主题配置（前缀固定 `^b`，配色固定），拖拽。

合计约 2.5–3 周（不算等 M3/M4）。T1 单独就有用。

## 10. 风险（坦白版）

1. **不解决当前最痛的问题。** Captain 不回复、看不到它在干嘛，换成 TUI 照样会发生。应该先（或同时）把真机冒烟测试那条线修绿。
   我建议 T1 和那条线并行，但 T1 的完成也按真机冒烟的标准算。
2. **终端里的终端很难做对**（T1 就要面对）：Claude Code 本身是重绘很多的全屏 TUI，再被我们模拟一遍画进小窗格，CJK 宽度、emoji、
   光标位置、鼠标事件都是坑。这是 T1 最大的风险；`capi run attach` 全屏直通是退路。
3. **Ink 的性能**：Ink 每次状态变化重新排版整棵树，多个活终端同时刷新可能卡或闪。备选方案是终端 pane 自己画（§7）。
4. **键位冲突**：任何前缀都会和某个程序冲突（`Ctrl+b` 撞 Claude Code 和 tmux，`Ctrl+a` 撞 readline 行首）。
5. **第三套界面的维护成本**。缓解见 §8，但不是零。
6. **公司电脑**：`capi` 已经在公司电脑上跑通 daemon/端口（#9），TUI 是同一个 Node 进程加纯 JS 依赖，风险低；
   但 Ink 依赖要能从公司的 npm 镜像装到（打包进 tarball 的话不需要现场装）。

## 11. 需要你拍板

- **Q1** 做不做：同意先做 T1，用一周再定 T2/T3 吗？
- **Q2** 前缀键：`Ctrl+b`（tmux/herdr 习惯，`^b ^b` 透传给 Claude Code）还是别的？
- **Q3** 改 TECH_DESIGN：§1 / §7.8 的"不做全屏 TUI"改掉，§4.1 依赖表加 `tui`（依赖 protocol + cli），§16 里程碑插入 T1–T3。
- **Q4** Electron 降优先级（只建议，不在本提案范围内执行）。
- **Q5** PR 的 `r` 标 ready：经 Captain（慢一点，但所有对外动作都过 Captain）还是 TUI 本地直接调 `gh pr ready`（快，但绕过了 Captain）？我倾向经 Captain。
- **Q6** 计划里的 "wave" 在界面上叫"批次"？
- **Q7** 方框树默认横排还是竖排？我建议默认横排，`v` 切换，不记忆。
