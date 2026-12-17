# PR #188 真机验收（730ea85，branch claude/project-thread-w5zdga）

## 结果总览

| 检查 | 结果 |
|---|---|
| A gh 隔离 | PASS |
| B 无头 Captain 的 ctxPct，以及 TUI 显示 | PASS |
| C resume 后的 cost | PASS |
| D inbox 回复说明 | PASS |
| E proc.json | PASS |

- 总花费（`capi run cost`）约 **$0.045**：
  - 任务 $0.0379：leader $0.0102、worker $0.0191、verifier $0.0086
  - Captain $0.0067
- 时间：11:22–11:31Z，约 9 分钟。

## 环境

- **代码**：`~/repos/captain-182`。这是 captain-ide 的 worktree，detach 在 origin/claude/project-thread-w5zdga（730ea85）。装依赖用 `corepack pnpm install --frozen-lockfile`，cli 和 tui 的 bundle 都重新 build 过。
- **home**：`~/repos/captain-182-accept-home`，测试前是全新的。
- **workspace**：`~/repos/captain-182-accept-work/demo`，origin 指向本地 bare 仓库 `../origin.git`。
- **daemon**：前台运行 `node packages/daemon/src/main.ts`，web 端口 4917。
  - 所有角色都用 haiku。
  - 没有设 CAPTAIN_GITHUB_WATCH。
  - 没有用 launchd。
  - 没碰 `~/.captain`、captain-main 和 dev.captain.daemon。
- **录屏**：只录了我开的 TUI 窗口（Terminal 窗口 id 8709），用 `screencapture -x -o -l 8709` 循环抓帧，再用 ffmpeg 拼起来，得到 `D-ctxpct.mp4`，约 24 秒。

## A：gh 隔离 — PASS

第一次启动后：

- `capi source list --json` 返回 `{"ok":true,"data":{"items":[]}}`，没有 gh-mine。
- `ls $CAPTAIN_HOME/sources.seeded` 返回 No such file or directory。
- daemon 日志里搜不到 gh 或 github。

证据：A-gh-isolation.txt。

## B：无头 Captain 的 ctxPct — PASS

我执行了 `capi captain send "Reply with one short sentence."`，得到 `outcome: delivered`，Captain 回了一句话。

之后 `capi run list --json` 里 Captain run 的数据是：

```
{'id': 'r_01a283bde5617042b37f227109f20b28', 'role': 'captain', 'state': 'idle', 'ctxTokens': 18000, 'ctxWindow': 1000000, 'ctxPct': 1.8, 'costUsd': 0.00299913}
```

- 18000 / 1000000 = 1.8%，和 ctxPct 一致。
- 18000 正好等于最后一条 assistant 消息的 `input 2 + cache_creation 965 + cache_read 17033`。
- `ctxWindow` 取自 result 行的 `modelUsage["claude-haiku-5-5"].contextWindow = 1000000`。
- 第二轮之后，ctxTokens 变成 18066，ctxPct 仍是 1.8（B-runlist2.json）。

原始 stream-json 存在 B-raw-stream.jsonl，共 3 行：两条带 `message.usage` 的 assistant，一条带 `modelUsage` 的 result。其中两行的要点：

```
ASSISTANT usage {'input_tokens': 2, 'cache_creation_input_tokens': 965, 'cache_read_input_tokens': 17033, 'output_tokens': 3, ...}
RESULT modelUsage {'claude-haiku-5-5': {'inputTokens': 4, 'outputTokens': 464, 'cacheReadInputTokens': 22313, 'cacheCreationInputTokens': 12718, 'costUSD': 0.00299913, 'contextWindow': 1000000, 'maxOutputTokens': 128000, ...}}
```

TUI（160×45）的 Captain 栏标题显示 `captain · haiku · ctx 2% · $0.003`，见 shot-tui.png。录屏 `D-ctxpct.mp4` 的过程：录到第 5 秒时我又发了一条消息，Captain 回复后标题仍是 ctx 2%，见 shot-tui-end.png。

## C：resume 后的 cost — PASS

步骤：

1. 新建任务 t_…92ac，然后 `capi run start … --role worker`，brief 是 "Write hello.txt with one line, commit, then stop and wait."。
2. worker 提交了 b07ec71 "Add hello.txt" 后进入 idle，costUsd = **0.00544999**。
3. 我对测试 daemon（pid 67100，用 `lsof -t <home>/captaind.sock` 确认的）执行 `kill -9`，然后重新启动。

重启后的日志：

```
"run resumed after daemon restart","from":"r_01a283c06bfc70669d01fc953ee3834c","to":"r_01a283c0e8bd7048a19c30e686dfe2a6"
"recovery":{"resumed":["r_01a283c0e8bd7048a19c30e686dfe2a6"]...}
```

接着我执行 `capi run send r_01a283c0e8bd… --text 'Reply with one word: ok. Do nothing else.'`，得到 `outcome: delivered`（via pty）。

结果：

```
r_01a283c0e8bd… idle  resumedFrom r_01a283c06bfc…  cost 0.00305835   ← 只算自己的花费（resume 那轮 0.00252 + 这条消息 0.00053）
r_01a283c06bfc… interrupted                         cost 0.00544999
sum run list (task) 0.00850834
capi run cost <task> tasks.usd 0.00850834
```

- resume 出来的 run 只算它自己的花费（0.0031），远小于第一个 run（0.0054）。
- run list 中两个 run 的和等于 `capi run cost` 的 tasks.usd。

证据：C-runs-after.json、C-cost-after.json。

## D：inbox 回复说明 — PASS

我建了父任务「D parent」和子任务「D child」。子任务的 brief 是："Before starting, ask your leader which file name to use with `capi ask create`, wait for the answer, then reply to acknowledge it and do the work."

worker 的 transcript 是 `~/.claude/projects/-Users-lukewang-repos-captain-182-accept-home-worktrees-t-01a283c1d67f70359e63fafe125bb167/361a2fa7-….jsonl`，整理后的版本在 D-worker-tx.txt。关键几行：

```
11:27:42 TOOL_USE Bash capi ask create "Which file name should I use for the greeting file ..." --task-id t_…b167
         → ask a_01a283c21038701585f945ba080aa610, routeTo: leader:r_01a283c1d7ce7027a24133a1dec4fcdd
11:27:48 QUEUED(peer) {"kind": "peer", "from": "unknown", ...}
    [Captain] Answer to your question a_080aa610 from run:r_01a283c1d7ce7027a24133a1dec4fcdd:
    greeting.txt

    (Delivered by the Captain daemon. Nobody can receive a SendMessage reply to this: to answer or ask, use `capi ask create`; to record something on your task, use `capi task log`.)
11:27:52 ASSIST The leader answered `greeting.txt`. I'll acknowledge that, then write the file and commit.
11:27:53 TOOL_USE Bash capi ask create "Acknowledged: I will use greeting.txt ..." --task-id t_…b167
11:27:56 TOOL_USE Write greeting.txt ("hello\n") → commit → capi task log --kind evidence → capi task set --intent verify
```

- worker 一共调用了 **0 次 SendMessage**：`grep -c '"name":"SendMessage"'` 结果为 0。它是用 `capi ask create` 来确认收到答案的。
- leader 那边，问题送到时末尾也带着同样的说明（见 `capi run screen` 的输出），它用 `capi ask answer` 回答。
- 子任务和父任务最后都 done，verifier 也通过了。

## E：proc.json — PASS

所有 run 结束后：

- `grep -c "proc record refresh failed" daemon.log` 结果为 **0**。
- `find $CAPTAIN_HOME/runs -name proc.json` 没有结果，9 个 run 目录里都没有 proc.json。

证据：E-proc.txt。测试运行中，活着的 Captain run 目录里是有 proc.json 的；run 结束后就清掉了。

## 发现的问题（PR 本身的检查都通过了）

1. **同一个任务上出现了两个 leader。**
   - 我先用 `capi run start <parent> --role leader` 手动起了一个 leader（r_…1d7ce）。4 秒后，daemon 自己又在同一个任务上起了一个 leader（r_…e7bd），日志是 `"leader started"`。
   - worker 的问题路由给了我手动起的那个。
   - 树完成时，daemon 只停掉了它自己起的 leader（`leader stopped: its task is finished`）。我起的那个还在跑 5 分钟的轮询，直到我手动 stop。
   - 被 kill 的那个 leader 的 costUsd 停在最后一次 result，可能少算了一点。
2. **worker 用 `capi ask create` 来“确认收到”，于是又产生了一个问题，送给了 leader。** 后来这个问题被关闭为 dismissed。原因是 brief 里要求它 "reply to acknowledge"，而它没有别的回复渠道。不严重，但说明“告知已收到”这种消息没有合适的去处。
3. **这个 home 里 scheduler 和自动 verify 都是开着的。** 我没有设 SCHEDULER 和 AUTO_VERIFY，子任务被 scheduler 自动启动了。这符合非 test-mode 的默认值，只是记一下。
4. **Captain 用中文回答了英文消息。** 原因是 agent 读到了 Luke 的 `~/.claude/CLAUDE.md`（里面要求始终用中文），这不是这次 PR 引起的问题。
5. **costIsEstimate 不一致**：worker 和 leader 的 costIsEstimate 是 true，Captain 和 verifier 是 false。不影响这次的检查。

## 清理

- 测试 daemon（pid 70845）已用 SIGTERM 停掉，没有残留的 claude 进程。
- TUI 进程已先杀掉，窗口 8709 已关闭。
- `~/.claude.json` 删除了 4 条 captain-182-accept 的 trust 记录：3 个任务 worktree，加上 workspace demo。
  - 测试前的备份：claude.json.before-pr188.bak
  - 清理前的备份：claude.json.before-pr188-cleanup.bak
- `~/repos/captain-182`、`captain-182-accept-home`、`captain-182-accept-work` 和报告目录都保留着，供检查。
- 测试过程中没有出现 macOS 权限框。
