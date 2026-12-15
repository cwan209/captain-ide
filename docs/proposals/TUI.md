# 提案：Captain 的 herdr 风格 TUI（`capi tui`）

> 状态：提案，等 Luke 拍板。日期 2026-12-15。只是方案，没有实现代码。
> 这是**设计变更**：TECH_DESIGN §1 / §7.8 写的是"v1 不做全屏 TUI，只有 `capi` + `capi run attach`"。

## 0. 结论先说

- **建议做，但分三步，第一步故意做小**（约 3–4 天）：一个全屏 `capi tui`，左边任务和 Needs you，中间 Captain 聊天，
  选中 run 后按键全屏进它的终端（直通，不做模拟），一键回来。先在公司电脑上用起来，再决定要不要做真正的分屏。
- **自己做多路复用，不建在 tmux 或 herdr 之上。** pty 已经在 daemon 手里，再套一层 tmux/herdr 等于两个"持有终端的
  服务"叠在一起，状态也要算两遍。
- **选型：Ink（React for CLI）+ `@xterm/headless`，纯 JS。** 不选 OpenTUI（要原生模块 + Node 26 实验 FFI），
  不选 blessed（没人维护）。
- **坦白说：TUI 修不了你上次遇到的"Captain 不回复、看不到它在干嘛"。** 那是可靠性和可见性问题，归"真机冒烟测试"那条线。
  TUI 解决的是另一件事：公司电脑上 Electron 没签名、浏览器有管控扩展，而终端一定能用，而且你本来就是从 herdr 过来的。
- protocol v1 **不用改**。第一步和第二步只用已有方法和终端帧。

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
| workspace（侧边栏，汇总状态） | 顶层任务（左栏，带徽标） | 和首页设计一致：只列顶层，子任务问题/失败汇总成徽标 |
| 侧边栏的 agent 列表 | **不做全局 agent 列表**；选中任务后列它的 run | 设计里定过"agent 是临时的，任务才是单位" |
| pane | 一个 run 的终端；Captain 聊天也是一个 pane | |
| tab | 视图：Home / Tree / Needs you | |
| blocked 状态 | Needs you（asks），能直接在 TUI 里回答 | 我们的是确定的，不用猜屏幕 |
| detach / reattach | 本来就有：daemon 持有一切，TUI 只是又一个客户端 | 和网页、Electron 同时开也行 |
| 后台状态变化通知 | 终端响铃 + OSC 9 通知；daemon 的 macOS 通知照旧 | |

## 3. 布局草图

设计稿（9 屏：Home、全屏 run、Needs you、分屏、树大纲、键位、单棵任务树、任务详情、Planner；状态用 emoji）：https://claude.ai/artifact/LQqj2hLpBhvQgF88ZRdKx1 。下面是 ASCII 版（第一版，已过时，以设计稿为准）。

**12/16 照 herdr 真实界面（仓库截图 + 文档）修正后的设计**：
- 固定左侧边栏 = herdr 的 Spaces + Agents 面板：上面是编号的顶层任务（emoji 状态 + 第二行进度），中间 Needs you，下面是当前任务的 run 和状态，底部 Captain 状态。
- 右边全是 pane，pane 里就是 agent 的**真终端**（细圆角边框，聚焦的 pane 蓝框），没有顶栏、没有常驻快捷键栏；只有 NAVIGATE 模式才出现底部提示条。
- 每个任务 = tmux 的 window，任务内的 tab：terminals / tree / detail / plan。
- Needs you 做成 herdr Goto picker 那样的弹窗，按任务分组，可过滤。
- 借 herdr 的 `done` 状态：run 完成但你还没看过（🔵），看过才变 idle。
- 参考点：herdr 用 libghostty-vt（Zig 原生库）做终端模拟；我们用纯 JS 的 `@xterm/headless`，CJK/性能风险更大（§10）。多客户端时 pane 尺寸也是"最后交互的客户端说了算"，和我们 daemon 现在的规则一样。

**Home（默认）**

```
┌ Captain ● working  ctx 41%  ckpt 38m ┬───────────────────────────────────────────────────────────┐
│ TASKS                                │ CAPTAIN                                                    │
│ ▸ ● Fix login retry      2/5  ?1     │ you  看一下 PR 12 为什么红了                                │
│   ◐ Wiki import          0/3         │ cap  ▸ 3 tool calls (capi run log, gh pr checks…)           │
│   ○ Connector settings   draft       │ cap  e2e 在 macOS 上超时，是 fake-gh 没起来。我让 r_7c 去修。 │
│   ✓ Rename cap → capi    done        │ ── agent: r_7c ended (exit 0) ─────────────────────────     │
│                                      │                                                            │
│ NEEDS YOU (2)                        │                                                            │
│ ! r_7c 想跑 rm -rf dist   [a]nswer   │                                                            │
│ ? leader: 选 A 还是 B     [a]nswer   │                                                            │
│                                      ├────────────────────────────────────────────────────────────┤
│ RUNS of "Fix login retry"            │ > _                                                        │
│   r_7c worker  working   2m          │                                                            │
│   r_3a leader  idle      14m         │                                                            │
└──────────────────────────────────────┴────────────────────────────────────────────────────────────┘
 ^b ? keys  ^b t tree  ^b n needs-you  enter open  ^b z zoom-run  ^b q detach            capi tui
```

**选中 run 后（第二步才有分屏；第一步是全屏直通）**

```
┌ TASKS (折叠成窄栏) ┬ r_7c worker · Fix login retry · working ───────────┬ CAPTAIN ─────────────────┐
│ ▸● Fix login 2/5 ?1│ ╭──────────────────────────────────────────────╮ │ cap  r_7c 在修 fake-gh … │
│  ◐ Wiki import     │ │ ✻ Running tests…                              │ │                          │
│  ○ Connector …     │ │   pnpm test:blackbox --filter github          │ │                          │
│ NEEDS YOU 2        │ │                                               │ │                          │
│                    │ ╰──────────────────────────────────────────────╯ │ > _                      │
└────────────────────┴───────────────────────────────────────────────────┴──────────────────────────┘
 TERMINAL MODE — keys go to r_7c · ^b ^b sends ^b · ^b q back
```

**Tree（`^b t`）**：顶层任务的子树，缩进大纲 + 状态 + 依赖箭头的文字版（`⇠ t_3a`）。树图（React Flow）在终端里画不好，
不硬画；要看图开网页版（`^b w` 调 `capi open` 定位到同一个任务）。

## 4. 键位（Luke 12/16：照 tmux）

- 前缀 `Ctrl+b`，键位照 tmux。概念直接对上：session = 工作区（仓库），**window = 一个顶层任务**，pane = run 的真终端或 Captain 聊天。
- tmux 原样：`^b d` 脱离、`^b c` 新任务、`^b n/p` 下/上个任务、`^b 0–9` 跳转、`^b w` choose-tree（任务树）、`^b ,` 改名、
  `^b &` 归档、`^b %` / `^b "` 分屏、`^b o` / 方向键换 pane、`^b z` 放大、`^b x` 关 pane（run 不停）、`^b [` 翻屏、`^b :` 命令行（敲 capi 命令）、`^b ?` 帮助。
- Captain 自己加的：`^b a` Needs you、`^b C` Captain 聊天、`^b P` Planner、`^b B` 浏览器开当前页。
- 不在 pane 里时有单键导航（`j/k`、`enter`、`a`、`z`、`s`、`i`）；在真终端 pane 里，除了 `^b` 开头的，所有键都给 claude。
- 已知冲突：Claude Code 自己用 `Ctrl+b`（Bash 放后台），所以要 `^b ^b` 透传；Luke 如果在 tmux 里跑 `capi tui`，得改其中一个的前缀。

## 5. 和 daemon / protocol v1 对接

TUI 是第四个客户端（Electron、网页、`capi` 之后），走同一个 Unix socket、同一套帧。**不需要新方法。**

| 需要的东西 | 用什么（都已在 v1） |
|---|---|
| 左栏任务 + 徽标 | `task.tree`，`sub` 订阅 `task.*` / `run.*` / `ask.*` 事件增量刷新 |
| Needs you | `ask.list`、`ask.answer` / `ask.decide` |
| Captain 聊天 | `captain.status`、`captain.history`、`captain.send`，事件 `captain.message_added` |
| run 列表与操作 | `run.list`、`run.start`、`run.stop`、`run.send`、`run.takeover` |
| 进终端 | 终端连接：`attach {runId, cols, rows}` → snapshot / output / input / resize 二进制帧 |
| 打开网页版同一位置 | 本地命令 `capi open` |

几个需要说清楚的点：

1. **`capi run attach` 目前其实没实现**（§7.8 设计了，代码里搜不到）。第一步顺手把它做了，TUI 的"全屏进 run"和它共用一段代码。
2. **pty 尺寸只有一个**：daemon 现在的规则是"最后一个 attach 或 resize 的客户端说了算"（`server/connection.ts`）。
   TUI 分屏时 pane 小，agent 的 pty 会被缩小；同时开着网页版，网页里那个终端也会跟着变。herdr 没有这个问题，因为只有它一个客户端。
   第一步全屏直通不受影响；第二步要么接受（谁在看谁说了算），要么 daemon 改成"取所有客户端的最小值"（tmux 的做法），
   后者只是 daemon 内部行为，不改协议。
3. **认证**：和 `capi` 一样靠 socket 文件权限，身份是 `user`。不涉及网页版的一次性登录码。
4. **订阅断线**：重连时带 `sinceSeq` 续上，和网页版一样。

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
| 自己写 cell 网格 + diff 渲染 | 备选 | 如果 Ink 在第二步刷多个终端 pane 时太慢或闪，终端 pane 这一块绕开 Ink 自己画 |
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

> Luke 12/16：pane 里的终端必须是**真终端**（agent 的 pty，能直接打字、斜杠命令、Esc 都能用），TUI 跑在 iTerm2 / Terminal 里，不是 Electron 那种壳。
> 所以"终端里嵌真终端"（客户端 `@xterm/headless` 模拟 + 画进 pane）不能再推到 T2，**挪进 T1**，T1 变成约 6–7 天。全屏直通保留，作为模拟出问题时的退路。


估算按这个项目前面各条线的实际速度（agent 写、CI 验、Mac mini 真机冒烟），日历时间，不含你 review 的等待。

**T1 · 能用的最小 TUI（3–4 天）**
- `capi run attach`（全屏直通，`Ctrl+]` 脱离）——补上 §7.8 欠的。
- `capi tui`：Home 布局（任务列表 + 徽标、Needs you、选中任务的 run、Captain 聊天 + 输入框、状态栏）；
  导航模式键位；在 TUI 里回答 ask；`enter`/`^b z` 进 run 全屏直通，`^b q` 回来；`^b w` 用网页版打开同一任务。
- 测试：黑盒里用 node-pty 起 `capi tui` + fake agent，用 `@xterm/headless` 读屏断言；真机冒烟按新的完成定义
  （Mac mini 全新安装 + 真 Claude，每步截终端屏，另一个 agent 核对截图）。
- Demo：终端录屏视频（Xvfb + xterm + ffmpeg，沿用现有录制脚本）。

**T2 · 真分屏（4–5 天，用过 T1 再决定做不做）**
- pane 里嵌活的 agent 终端（客户端 `@xterm/headless` 模拟 + 画进 pane）、终端/前缀/导航三种模式、分屏和调整大小、鼠标点击聚焦。
- daemon 的多客户端 pty 尺寸策略（§5 第 2 点）。
- CJK 宽字符、颜色、光标在"终端里的终端"里正确（你会打中文，这一块必须专门测）。

**T3 · 补全（约 3 天）**
- 任务详情页（T1 末尾就可以先做：它主要是读 + 已有的 run 操作）、单棵任务树（按 wave 分列、直角连线）。
- Planner：计划树编辑（模型/effort、缩进改父、菜单）、PLAN.md 散文、选文字评论。依赖 M4 的计划后端先做出来；终端里选文字评论是最别扭的一块。
- Tree 视图（缩进大纲）、任务操作（新建/改状态/归档）、Needs you 逐棵树 review、后台状态变化通知（响铃 + OSC 9）、
  键位和主题配置、`^b ?` 帮助。

合计约 2 周。T1 单独就有用，T2/T3 可以不做。

## 10. 风险（坦白版）

1. **不解决当前最痛的问题。** Captain 不回复、看不到它在干嘛，换成 TUI 照样会发生。应该先（或同时）把真机冒烟测试那条线修绿。
   我建议 T1 和那条线并行，但 T1 的完成也按真机冒烟的标准算。
2. **终端里的终端很难做对**（T2）：Claude Code 本身是重绘很多的全屏 TUI，再被我们模拟一遍画进小窗格，CJK 宽度、emoji、
   光标位置、鼠标事件都是坑。T1 故意用全屏直通绕开它。
3. **Ink 的性能**：Ink 每次状态变化重新排版整棵树，多个活终端同时刷新可能卡或闪。备选方案是终端 pane 自己画（§7）。
4. **键位冲突**：任何前缀都会和某个程序冲突（`Ctrl+b` 撞 Claude Code 和 tmux，`Ctrl+a` 撞 readline 行首）。
5. **第三套界面的维护成本**。缓解见 §8，但不是零。
6. **公司电脑**：`capi` 已经在公司电脑上跑通 daemon/端口（#9），TUI 是同一个 Node 进程加纯 JS 依赖，风险低；
   但 Ink 依赖要能从公司的 npm 镜像装到（打包进 tarball 的话不需要现场装）。

## 11. 需要你拍板

- **Q1** 做不做：同意按 T1 → 用一周 → 再定 T2 的节奏吗？
- **Q2** 前缀键：`Ctrl+b`（herdr 习惯，`^b ^b` 透传）还是别的？
- **Q3** 改 TECH_DESIGN：§1 / §7.8 的"不做全屏 TUI"改掉，§4.1 依赖表加 `tui`（依赖 protocol + cli），§16 里程碑插入 T1–T3。
- **Q4** Electron 降优先级（只建议，不在本提案范围内执行）。
