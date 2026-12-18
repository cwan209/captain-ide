# capi-mux R2 验收（v2 L1）— 2026-12-18，Mac mini

> 后续：Bug 1、Bug 2 和"后台窗口尺寸"小问题都已在 PR #223（main 756d52d）修复；同一 PR 还修了一个本次验收引出的问题：不读数据的客户端会让 server 卡住。截图、视频和驱动脚本不在仓库里，放在 Mac mini 的 `~/repos/captain-mux-r2-reports/2026-12-18/`。

被测：`cwan209/captain-ide` main `bd9ffd5`（feat(mux): save and restore the layout, pass notifications through (v2 L1) (#221)），worktree `~/repos/captain-mux-r2`，`cargo build -p captain-mux --release`（18.6 s）。

环境：macOS 27.2.1 (26B131)，Terminal.app 2.15（Basic 描述文件），Claude Code 2.1.352（`--model haiku` = Haiku 5.5），cargo 1.99.1。

## 方法

- 一个 Terminal.app 窗口（160×45，window id 9836），用 `open -a Terminal launch.command` 打开，里面跑 `kit/relay.py`：在 pty 里运行 `capi-mux --socket /tmp/capi-mux-r2/A/s --state /tmp/capi-mux-r2/A/layout.json attach -- /bin/zsh -f`，输出原样交给 Terminal.app 渲染。
- **输入是注入的字节**：通过 relay 的 unix socket 写进 capi-mux 客户端的 stdin（`kit/k.py`）。没有用 AppleScript 按键（需要辅助功能授权）。鼠标是注入的 SGR 1006 序列。
- 控制接口用 `kit/ctl.py`：按 `proto.rs` 的帧格式（`[4][len BE][JSON]`）发一个 `control::Request`，读 `CONTROL_REPLY`。
- 截图和录屏只抓这一个窗口（`screencapture -x -o -l 9836` 逐帧，再用 ffmpeg 拼成视频）。
- 改窗口尺寸：往窗口的 tty 写 `ESC[8;45;<cols>t`。

## 结果

| 场景 | 结果 |
|---|---|
| `cargo test -p captain-mux --locked` | **PASS**：单元 35/35，e2e 12/12，1 个 ignored（`claude_screen`，需要 claude CLI）；`LANG` 为空也能过 |
| A 多窗口 | **PASS** |
| B 控制接口 + 30 列侧栏 | **PASS** |
| C 新窗格继承 cwd | **PASS**（显示为物理路径 `/private/tmp`） |
| D 鼠标选择复制 | **PASS** |
| E 布局持久化 | **PASS**（功能本身），但发现 Bug 1 |
| F 通知透传 | **PASS**（字节层面）；Terminal.app 窗口上看不到任何东西 |
| G 真 Claude | **PASS**（Shift+Enter 为注入字节） |

### A 多窗口
`^b c` 新建第 2 个窗口。状态栏显示 `0:zsh  1:shell`，当前窗口高亮，后面跟着焦点窗格的标题。`^b n` 切到 0（从 1 往后绕回 0），`^b p` 切到 1，`^b 0` 切到 0，`^b 1` 切到 1，每次的内容和高亮都对。
截图：`shots/A1-window0.png`、`A2-window1-created.png`、`A3-after-n.png`、`A4-after-p.png`、`A5-after-0.png`、`A6-after-1.png`

### B 控制接口：30 列侧栏
请求：
`{"op":"split","target":2,"dir":"horizontal","size":{"cells":30},"before":true,"focus":false,"pane":{"tag":"sidebar","argv":["/bin/sh","-c","while :; do clear; printf \"SIDEBAR\\ncols=%s\\n\" $(tput cols); sleep 1; done"]}}`
回复 `{"Ok":{"kind":"pane","id":3}}`。之后 `list` 显示 `sidebar` 窗格为 30×44，在 shell 左边，焦点留在 shell。

把 Terminal 窗口改成不同列数后，`list` 的结果和侧栏自己报告的 `tput cols` 都是 30：

| 窗口列数 | 侧栏 | shell |
|---|---|---|
| 110 | 30 | 79 |
| 200 | 30 | 169 |
| 80 | 30 | 49 |
| 160 | 30 | 129 |

截图：`shots/B1-sidebar-160.png`、`B-resize-110.png`、`B-resize-200.png`、`B-resize-80.png`、`B-resize-160.png`；视频 `videos/r2-video1-windows-sidebar.mp4`

### C 新窗格的 cwd
在窗格里 `cd /tmp` 后 `^b %`，新窗格里 `pwd` 输出 `/private/tmp`。macOS 上 `/tmp` 是指向 `/private/tmp` 的符号链接，目录相同；只是丢了用户输入的逻辑路径，因为 cwd 是通过 `proc_pidinfo` 取的物理路径。
截图：`shots/C1-new-pane-cwd.png`

### D 鼠标选择复制
在没开鼠标模式的 shell 窗格里注入：按下 `ESC[<0;97;2M` → 拖动 `ESC[<32;100/104/108;2M` → 松开 `ESC[<0;108;2m`。拖动过程中选区反显正确（`shots/D1-selecting.png`）。松开后 `pbpaste` 得到 `/private/tmp`，正好是选中的 12 个字符。
mux 同时发了 OSC 52 并调用了 `pbcopy`；Terminal.app 不处理 OSC 52，所以起作用的是 `pbcopy`。测试前用 `pbpaste` 存下了剪贴板，测完已写回并比对一致。

### E 布局持久化
布局：窗口 0 上下分屏，两个 shell 分别在 `…/work/deep` 和 `…/work/deep/dir`；窗口 1 是 30 列侧栏加左右两个 shell，都在 `/tmp`。等 3 秒后 `layout.json` 里记下了所有分屏、尺寸（含 `cells:30`）、焦点、tag 和每个窗格的 cwd。
`kill-server` 后用同一个 socket 和 state 重新 `attach`，约 3 秒内恢复：

| | 之前 | 之后 |
|---|---|---|
| 窗口 0 | 上下分屏 160×22 / 160×21，cwd `deep`、`deep/dir` | 相同；选中后尺寸 160×22 / 160×21，提示符分别是 `deep`、`dir` |
| 窗口 1（活动） | sidebar 30×44，shell 64×44 ×2，cwd `/tmp` | 相同，tag `sidebar` 保留，仍是活动窗口 |

所有窗格的 `restored` 都是 `true`。侧栏原来跑的 `sh` 循环没有恢复，变成了占位 shell：这符合设计，由窗格的拥有者用 `respawn` 重新启动。
截图：`shots/E1-before-kill-w0.png`、`E2-before-kill-w1.png`、`E3-server-killed.png`、`E4-restored-active-w1.png`、`E5-restored-w0.png`；视频 `videos/r2-video2-persist.mp4`

小问题：恢复后、还没切到窗口 0 时，`list` 显示窗口 0 的窗格是 80×11（像是按默认的 80×24 分的），切过去之后才变成 160×22。后台窗口里的程序在被看到之前拿到的是错误尺寸（之后会收到 SIGWINCH）。（#223 已修）

### F 通知透传
在窗格里运行 `printf '\033]9;hello from pane\007'; sleep 1; printf '\a'`：
- 无头 pty 抓 mux 发给外层终端的字节：`ESC]9;hello from pane BEL` 原样转发，`BEL` 也转发了一次。PASS
- mux 状态栏里，响铃的窗口标签 `1:shell` 变成红底（`shots/F2-bell.png`）。
- Terminal.app 窗口本身没有任何可见变化（它不处理 OSC 9）。Dock 的弹跳和角标没法确认，因为按规矩只能截自己的窗口。

### G 真 Claude
在窗口 0 下半个窗格（160×21）里运行 `cd /tmp/capi-mux-r2/cw && claude --model haiku`。信任提示 → 欢迎界面 → `say hi` 得到中文问候，渲染正确，输入框和状态行完整。
注入 kitty 编码的 Shift+Enter `ESC[13;2u` 后插入了换行、没有提交（`shots/G3-shift-enter.png`）。Terminal.app 的真实 Shift+Enter 只发 `\r`，真实按键没测。
空闲时 Claude 开着，采样 30 s（0.5 s 一次，54 次）：server CPU 平均 0.01%、最高 0.1%，RSS 2.7 MB；client 0.00%，1.4 MB。
截图：`shots/G1-trust.png`、`G2-hi.png`、`G3-shift-enter.png`；视频 `videos/r2-video3-claude.mp4`

## Bug

### Bug 1：外层终端的 `TERM_PROGRAM` / `TERM_SESSION_ID` 漏进窗格，导致 macOS 的 zsh 会话保存/恢复在窗格之间打架（#223 已修）
- 复现：
  1. 在 Terminal.app 里运行 `capi-mux --socket /tmp/x/s --state /tmp/x/l.json attach`；
  2. 在窗格里运行 `echo $TERM_PROGRAM $TERM_SESSION_ID`，输出 `Apple_Terminal <外层窗口的 SID>`，和外层窗口的值一样；
  3. 开几个窗格（新窗格用的是登录 zsh），然后 `capi-mux --socket /tmp/x/s kill-server`；
  4. 用同一个 socket 和 state 重新 attach。
- 现象：每个恢复出来的窗格都打印 `Restored session: <date>`，除了一个之外都打印 `rm: ~/.zsh_sessions/<外层窗口的 SID>.session: No such file or directory`（`shots/E4-restored-active-w1.png`）。
- 原因：`/etc/zshrc_Apple_Terminal` 看到 `TERM_PROGRAM=Apple_Terminal`，就在 shell 退出时把会话写到 `~/.zsh_sessions/$TERM_SESSION_ID.session`，在启动时 source 这个文件再删掉。所有窗格共用外层窗口的 SID，所以 kill-server 时多个 shell 往同一个文件里写，恢复时互相抢着删。这个会话文件也是外层 Terminal 窗口自己恢复会话要用的。
- 留下的痕迹：测试结束后 `~/.zsh_sessions/` 里留下一个由窗格 shell 写入的会话文件（内容只有一行 `echo Restored session: …`），已移到报告目录的 `leftovers/`。
- 修法（#223）：窗格里 `TERM_PROGRAM=capi-mux`，去掉 `TERM_SESSION_ID`、`TERM_PROGRAM_VERSION`、`ITERM_SESSION_ID` 等外层窗口的变量（tmux 也设成 `tmux`）。

### Bug 2（push 时发现，严重）：从 worktree push 时，pre-push 的 `rust` 任务会把共享 `.git` 改坏（#223 已修）
- 复现：在 `git worktree` 里（共用 `~/repos/captain-ide/.git`），装好 lefthook，运行 `git push origin HEAD:claude/project-thread-79bmmq`。pre-push 的 `rust` 任务会跑 `cargo test --locked`。
- 现象：
  1. 共享的 `~/repos/captain-ide/.git/config` 被写成 `core.bare = true`，主 checkout 里 `git status` 报 `fatal: this operation must be run in a work tree`；
  2. worktree 的 HEAD 上多了一个 commit `init`（作者 `t <t@t>`），把整个仓库替换成只剩 README（-155k 行）；
  3. `captain-daemon --lib` 测试失败：`could not lock config file …/captain-ide/.git/config: File exists`。
- 原因：git 运行 hook 时导出了 `GIT_DIR`。`captain-daemon/src/testkit.rs` 里的 `sh_git()` 没有去掉 `GIT_*`，于是 `init_repo()` 的 `git init`、`add`、`commit -m init`，以及 `domains/git/ship.rs` 测试里的 `git init --bare origin.git`，全都作用到了真正的仓库上。产品代码 `domains/git/cmd.rs` 已经清掉了 `GIT_*`，但测试的辅助函数没有。
- 恢复：`core.bare` 改回 `false`；worktree `reset --hard` 回自己的提交；主 checkout 的 index 未动。
- 修法（#223）：`sh_git()` 去掉所有 `GIT_*` 变量；main 上 pre-push 另外通过 `rust/scripts/clean-git-env.sh` 跑 cargo。修好后从 worktree push 已验证不再改坏仓库。

## 文件（都在 Mac mini 的 `~/repos/captain-mux-r2-reports/2026-12-18/`，只有本报告进了 git）
- `shots/`：25 张截图，全部只截了测试窗口
- `videos/r2-video1-windows-sidebar.mp4`（1:01）、`videos/r2-video2-persist.mp4`（0:54）、`videos/r2-video3-claude.mp4`（0:46）
- `kit/`：`relay.py`、`k.py`、`ctl.py`、`mk.sh`、`rec.sh`、`shot.sh`、`samp.sh`
- `leftovers/`：上面提到的 zsh 会话文件

## 清理
- 测试窗口已关；capi-mux server 已 kill；Claude 进程已结束；relay 已退出。
- `~/.claude.json` 里新加的测试目录信任条目已删。
- 剪贴板已还原并核对。
- 没碰 `~/.captain`、默认 socket 和 iTerm。
