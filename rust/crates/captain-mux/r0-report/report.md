# capi-mux R0 实机保真度测试 — 2026-12-18（Mac mini）

被测：`cwan209/captain-ide` 分支 `claude/project-thread-79bmmq` @ `a470cbe`（feat(mux): R0 spike of captain-mux and capi-mux），`rust/target/release/capi-mux`。

## 环境

| 项           | 版本                                              |
| ------------ | ------------------------------------------------- |
| macOS        | 27.2.1 (26B131)，显示器 5120×1440，1x             |
| Terminal.app | 2.15，Basic 描述文件（未开 “Use Option as Meta”） |
| iTerm2       | 3.7.9                                             |
| Claude Code  | 2.1.352（`claude --model haiku` = Haiku 5.5）     |
| Rust         | cargo 1.99.1（本机原本就有，没有装 rustup）       |

## 怎么测的（先读这段，决定了哪些结论可信）

- 每个测试窗口跑一个小 relay（`kit/relay.py`）：它在窗口里起一个 pty 运行 `capi-mux --socket /tmp/capi-mux-r0/<run>/s attach`，把子进程的输出**原样**写到终端，并额外开一个 unix socket 让我注入键盘/鼠标字节。所以**显示是真终端渲染的真字节**，但**输入是合成的**：
  - 键盘 = 直接写入 capi-mux 客户端 stdin 的字节（相当于终端已经编码好的按键）；
  - 鼠标 = 注入 SGR 1006 序列（`ESC[<b;x;yM/m`），等同于终端开着鼠标模式时会发出的字节。
  - 没有真实按键 / 真实鼠标事件：需要辅助功能或计算机控制授权，按规矩不碰。D（Shift+Enter）、输入法、真实鼠标拖拽因此只能 “needs Luke”。
- 截图/录屏只按窗口 id（`screencapture -x -o -l <wid>`，逐帧抓再用 ffmpeg 拼），没录过屏幕区域。
- 吞吐对比时 bare 和 mux 都经过同一个 relay，relay 本身的开销两边都有。

## 结果总表

| 项                                              | Terminal.app                                                                                         | iTerm2     |
| ----------------------------------------------- | ---------------------------------------------------------------------------------------------------- | ---------- |
| cargo build --release                           | PASS（24 s）                                                                                         | —          |
| cargo test                                      | PASS 26/26（1 ignored）；**但 `LANG` 为空时 e2e `shell_runs_and_shows_cjk` FAIL** → 已修（见 Bug 1） | —          |
| A 启动 + `%` 分屏 + 右侧 Claude                 | PASS                                                                                                 | needs Luke |
| B 中文/emoji/组合字符/框线/256 色/真彩/SGR 属性 | PASS（有 1 个已知类宽度问题，见 Bug 2）                                                              | needs Luke |
| C Claude 流式输出、拖边框重排、中文输入         | PASS（中文为注入字节；输入法 needs Luke）                                                            | needs Luke |
| D Shift+Enter                                   | needs Luke（字节层面 PASS，见下）                                                                    | needs Luke |
| E 鼠标：点击聚焦、拖竖边框、拖横边框、滚轮      | PASS（注入 SGR；真实鼠标 needs Luke）                                                                | needs Luke |
| F 吞吐                                          | PASS（mux 比裸终端还快）                                                                             | needs Luke |
| G 3 窗格 + 2 个 Claude 同时输出的 CPU           | PASS                                                                                                 | needs Luke |
| H `^b d` 分离 → 新窗口重连                      | PASS                                                                                                 | needs Luke |
| I 直接关掉终端窗口 → 新窗口重连                 | PASS                                                                                                 | needs Luke |

### 为什么 iTerm2 整列没测

- AppleScript 控制 iTerm2 会弹 “自动化” 授权框（这台机器上没授过），按规矩不碰。
- `open -a iTerm launch.command` **不会开新窗口**，而是把脚本当成新标签页塞进你已有的 iTerm2 窗口（当时是你的 `capi tui` 窗口），我的启动脚本还发了一个改窗口尺寸的请求（iTerm2 弹出 “A program has tried to resize the window” 提示条，被拦下了，没生效）。我发现后立刻退出 relay，标签页随即关闭；之后核对：你那个窗口的标题回到 `capi tui`、尺寸回到 2188×1112，和之前一样。我没往你的标签页输入过任何东西。
- 要补测：你在 iTerm2 里 Cmd+N 开一个新窗口，运行 `/tmp/capi-mux-r0/I2/launch.command`（已备好，不会改窗口尺寸），告诉我窗口开了，剩下的我来驱动。

## 逐项细节

### A 启动（Terminal.app）

`attach` 自动起 server；`^b %` 左右分屏，右侧焦点；`claude --model haiku` 正常启动，信任 `/private/tmp/capi-mux-r0/work` 后进入全屏 UI。边框、状态栏（`capi-mux  1:zsh  2:* Claude Code` + 快捷键提示）都正常，Claude 输入框和底部 “auto mode on” 一行完整可见。→ `shots/T-A-claude-start.png`

### B 显示保真（Terminal.app）

同一个脚本 `fid.sh`（标尺、中文+全角标点、🙂 👍🏽 👨‍👩‍👧 🇨🇳、e+U+0301、框线/块字符/盲文、256 色、24-bit 渐变、粗/斜/下划线/删除线/dim/反显/`4:3` 波浪线/真彩前景）分别在 capi-mux 窗格（zoom 到全宽）和裸 Terminal.app 里跑。

- 中文、全角标点、组合字符、框线、256 色、真彩渐变、粗/斜/下划线/dim/反显：**两边逐像素一致**。→ `shots/T-B-mux-crop.png` vs `shots/T-B-bare-crop.png`
- 删除线不显示、`ESC[4:3m` 显示成橄榄色背景：**裸 Terminal.app 也一样**（Terminal.app 不支持 SGR 9 和带冒号的子参数）。我抓了字节：capi-mux 原样转发 `ESC[0;4:3m`、`ESC[0;9m`，不是 mux 的问题。可选改进：对不支持的终端把 `4:x` 降级成 `4`。
- **ZWJ 家庭 emoji 不一致** → Bug 2。→ `shots/T-B-emoji-compare.png`（上 = 裸终端，下 = mux）

### C Claude 流式输出（Terminal.app）

- 150 行、300 行两次长回答，渲染正确，没有残帧、重复帧，颜色正确；输入框、状态行始终完整。
- 流式输出过程中反复拖竖边框（35↔80 列，6 轮）和 `^b Ctrl+←`，Claude UI 每次都即时重排，没有错位。→ `shots/T-C-drag-r2-a.png`、`T-C-drag-r4-b.png`、`T-C-stream-4-ctrl-arrow.png`、视频 1
- 中文：注入 “用一句中文回答：今天的海是什么颜色？🙂” → 输入框显示正确，回答的中文正确。→ `shots/T-C-chinese-typed.png`、`T-C-chinese-answer.png`。输入法上屏（真实按键）needs Luke。

### D Shift+Enter

- 字节层面：往 Claude 窗格注入 kitty 编码的 Shift+Enter `ESC[13;2u` → 插入换行不提交；注入 `ESC CR`（Option 作 Meta 时的 Option+Enter）→ 同样换行。→ `shots/T-D-injected-shift-enter.png`。说明 mux 把这两种编码都原样交给了 Claude。
- 真实按键：Terminal.app 的 Shift+Enter 只发 `\r`，无法区分；你的 Basic 描述文件没开 “Use Option as Meta”，所以 Option+Enter 大概率也只发 `\r`。代码里 mux 会把焦点窗格的 kitty 键盘模式镜像给外层终端（`server.rs` `ESC[=…;1u`），iTerm2 上理论可行。两者都需要你按一下：needs Luke。

### E 鼠标（Terminal.app，注入 SGR）

- 点击聚焦：PASS（点左/右/下窗格焦点都对；状态栏行点击无效，符合预期）。
- 拖竖边框：PASS（81→45→81、57→35→80→57 都准）。
- `^b "` 后拖横边框：没单独截到拖横边框的图（时间都花在 Claude 上了），e2e 测试 `split_drag_and_close` 覆盖了竖边框；横边框实机未验证，算 **未测**。
- 滚轮：shell 窗格进入 scrollback，右上角显示 `[15/298]`；Claude 窗格（Claude 开了鼠标模式）滚轮交给 Claude，Claude 出现 “Jump to bottom”。PASS → `shots/T-E-wheel-shell.png`、`T-E-wheel-claude.png`
- 副作用：有一次我从 Claude 窗格内部开始 “拖”，Claude 当成选择文本，自动把 `133. The d` 复制到了剪贴板（Claude 自己的 auto-copy）。你的剪贴板内容可能被这 10 个字符覆盖了。

### F 吞吐（Terminal.app，160×45，窗格 zoom 到全屏）

|                                     | 裸 Terminal.app | capi-mux 窗格                   |
| ----------------------------------- | --------------- | ------------------------------- |
| `seq 1 2000000`（real）             | 3.38 s          | 3.06 s                          |
| `cat` 50 MB 文本（41 万行）（real） | 1.85 s          | **0.39 s**                      |
| Terminal.app CPU（均值/峰值）       | 57.9% / 98%     | 3.3% / 10.5%                    |
| capi-mux server CPU（均值/峰值）    | —               | 45.5% / 125%                    |
| capi-mux client CPU                 | —               | 0.1% / 0.4%                     |
| server RSS                          | —               | 6 MB → 44 MB（scrollback 填满） |

mux 按帧合并输出，外层终端几乎不用干活；最后一屏内容和 `tail` 一致。洪水结束 2 s 内 server CPU 回到 0。→ `shots/T-F-after-flood.png`

### G 两个 Claude 同时输出（Terminal.app，3 窗格）

左上 shell、左下 Claude、右 Claude，两边各写 250 行诗（两次采样，共 ~95 s，0.5 s 一次）：

| 进程                                 | 平均 CPU                                     | 峰值 CPU | 峰值 RSS |
| ------------------------------------ | -------------------------------------------- | -------- | -------- |
| capi-mux server                      | 0.4–0.5%                                     | 1.2%     | 3.5 MB   |
| capi-mux client                      | 0.0%                                         | 0.1%     | 1.5 MB   |
| Terminal.app（整个进程，含其他窗口） | 6.7–8.4%                                     | 20%      | 52 MB    |
| 空闲 15 s（输出结束后）              | server 0.00% / client 0.00% / Terminal 0.03% |          |          |

注意：Haiku 大部分时间在 “thinking”，正文是一阵一阵出来的，两个 Claude 真正重叠输出的时间只有十几秒。→ `shots/T-G-two-claudes-3.png`、`T-G-two-claudes-b3.png`

### H 分离 / 重连

`^b d` → 窗口显示 `[capi-mux: detached]`，client 退出（exit 0），server 和 3 个窗格都在。新窗口 `capi-mux --socket … attach` → 布局、两个 Claude 的内容原样恢复，右侧 Claude 能继续回答（“still here”）。PASS → `shots/T-H-detached.png`、`T-H-reattached-claude-answers.png`

### I 关窗口不分离

对窗口里的进程发 SIGHUP（等同关窗口时终端发的挂断），client 随即退出、server 存活；再用 AppleScript 关掉该 Terminal 窗口。新窗口重连 → 窗格全在，Claude 继续回答（“survived window close”）。PASS → `shots/T-I-claude-after-close.png`、视频 3

## Bug / 发现

### Bug 1（测试，已修）：`LANG` 为空时 e2e `shell_runs_and_shows_cjk` 失败

- 复现：`env -u LANG cargo test -p captain-mux --test e2e` → `timed out waiting for echo output`，屏幕上是 `hi -------- ok`。
- 原因：e2e 里内层 shell 是 macOS 的 `/bin/sh`（bash），C locale 下它把输入的 “中文” 显示成 `--------`。mux 本身没问题：同样 LANG 为空时直接 `printf '\xe4\xb8\xad\xe6\x96\x87'`，mux 输出的就是正确 UTF-8 字节。
- 修复：e2e harness 给内层 shell 设 `LANG=en_US.UTF-8`（只改测试）。修后 `env -u LANG cargo test` 全过。

### Bug 2（已知类问题，未修）：ZWJ 序列被拆开

- 输入：`A👨‍👩‍👧B👍🏽C🇨🇳D`
- capi-mux 发给外层终端的字节：
  `A 👨 ZWJ ESC[1;4H 👩 ZWJ ESC[1;6H 👧 ESC[1;8H B 👍 ESC[1;11H 🏽 ESC[1;13H C 🇨🇳 D`
- 也就是说内层网格（alacritty_terminal）把每个 emoji 码点各算 2 列，ZWJ/肤色修饰符各占自己的格子，渲染时在中间插了绝对定位，外层终端因此拼不成一个字形：家庭 emoji 显示成 3 个独立的人（占 6 列），肤色修饰符单独占 2 列。国旗（两个 RI 在同一格）正常。
- 对比：裸 Terminal.app 自己也把家庭 emoji 画成一个怪字形并留出大片空白，两边对不齐的方式不一样，后面的 `|end` 位置不同。
- 影响：Claude 正文里很少出现 ZWJ 序列；中文、普通 emoji、国旗都对。建议 R1 再处理（需要按字素簇算宽度，或者渲染时不在簇中间插 CUP）。

### 发现 3（外观，疑似 Terminal.app 自身）：偶尔有一个 “‾” 残影

- 在新建窗格（`^b "`）左上角、以及窗格 zoom/unzoom 之后，会在某个格子顶部看到一条短横线，像空心光标的上边。
- 抓了 `^b "` 那一刻 mux 的全部输出：那个格子上没有写任何字符，只有光标移过去再 `ESC[?25h`、然后又移走。窗口不在前台时 Terminal.app 画的是空心光标，判断是 Terminal.app 的光标残影。需要在 iTerm2 上对照确认。

### 其他观察（不是 bug）

- 新建窗格用的是登录 shell（你的 zsh + conda `(base)` 提示符），不是 `attach -- <cmd>` 里的命令；状态栏的窗格名取自 OSC 标题，所以会显示 `lukewang@<主机名>`。
- Claude 窗格里一次性注入 “文字+`\r`” 会被 Claude 当成粘贴，`\r` 变换行不提交；分两次写就正常。这是我的驱动方式造成的，真人打字不会遇到。

## 视频（只录测试窗口）

截图和视频不进仓库（仓库是公开的，也太大）：放在项目文件 `demos/l1-r0/` 下。

- `videos/T-video1-split-claude-drag-2x.mp4`（1:45，2 倍速）：分屏 → 启动 Claude → 长回答流式输出中反复拖边框、`^b Ctrl+←`
- `videos/T-video2-cjk-emoji.mp4`（1:08）：显示保真脚本、zoom、往 Claude 里输入中文并得到中文回答
- `videos/T-video3-detach-close-reattach.mp4`（0:26）：`^b d` 分离 → 关窗口后在新窗口重连，Claude 继续回答

## 工具

`kit/`：`relay.py`（pty 中继 + 注入 socket）、`k.py`（注入字节）、`drag.sh`（SGR 拖拽）、`mk.sh`（生成窗口启动脚本）、`shot.sh` / `rec.sh`（按窗口 id 截图/录屏）、`samp.sh`（ps 采样）、`wins.swift`（列出窗口 id）、`fid.sh`（显示保真脚本）。
