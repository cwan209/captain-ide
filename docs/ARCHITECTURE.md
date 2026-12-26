# Quoll 架构（现在的样子）

这份文档说 Quoll **现在**怎么搭的，改代码前先读它。细节在每个模块开头的 `//!` 注释里，这里只说从单个文件里看不出来的东西。
[`TECH_DESIGN.md`](TECH_DESIGN.md) 是 2026-12-14 起的设计记录：代码注释里的 `§x.y` 指它的章节，"为什么这样定"去那里查；
两边不一致时，以代码和这份文档为准。线上协议看 [`PROTOCOL.md`](PROTOCOL.md)。

## 1. 一句话

Quoll 是一个人用的、以任务为单位的 agent IDE。后台进程 `captaind` 持有所有 agent 的终端、唯一的数据库和唯一的写路径；
`capi`（命令行）、Quoll.app（桌面版）和 agent 自己都是它的客户端。关掉窗口，agent 继续干活。

```mermaid
flowchart LR
  APP["Quoll.app<br/>captain-desktop"] --> SOCK
  CLI["capi<br/>captain-cli"] --> SOCK
  MCP["外部 MCP 客户端"] --> HTTP
  subgraph D["captaind（captain-daemon，和 capi 是同一个二进制）"]
    SOCK["Unix socket"] --> DISP["dispatch：参数、权限、结果检查"]
    HTTP["127.0.0.1 HTTP：MCP、连接器登录回调"] --> DISP
    DISP --> DOM["domains"]
    DOM --> CORE["captain-core：SQLite"]
    DOM --> ADP["captain-adapters：Claude Code"]
    DOM --> SUP["supervisor：进程、pty、画面"]
  end
  SUP --> AG["agent 进程"]
  AG -- "capi hook / capi 命令" --> SOCK
```

## 2. Crate

| crate | 负责 | 不许 |
|---|---|---|
| `captain-protocol` | 协议的帧、错误码、id；内嵌 `packages/protocol/api/` 的快照，按它检查参数和结果 | 做 IO |
| `captain-core` | 数据库、迁移（`migrations/`）、所有写命令和查询 | 碰数据库和备份以外的 IO；写命令里 `await` |
| `captain-adapters` | 把 Quoll 的意思翻译成某个 agent 程序的启动参数、按键、hook，再翻译回来 | 起进程（那是 supervisor 的事） |
| `captain-mux` | 一个 pty、它的终端模拟、程序上报的状态 | 知道"任务"是什么 |
| `captain-daemon` | 把上面几个接起来：服务端、权限、所有业务 domain | |
| `captain-client` | 连 daemon 的客户端库（阻塞式，每条连接一个读线程） | |
| `captain-cli` | `capi`；命令由协议的方法表生成 | 从命令行代码里直接调 daemon |
| `captain-web` | 在桌面版窗口里显示 agent 写的网页，并把它和本机隔开（macOS 的 WebKit） | 让网页读自己文件夹以外的文件、连本机端口 |
| `captain-desktop` | Quoll.app（GPUI） | 绕过协议 |

依赖方向在根目录 `CLAUDE.md` 的表里。TypeScript 只剩协议的源头（`packages/protocol`）、黑盒测试和脚本。

## 3. 一次调用怎么走

1. 连接先 `hello`，此时就定下**对方是谁**（`caller.rs`）：拿 `user.key` 的是人，拿 run token 的是某个 agent，拿外部 token 的是外部客户端。
2. `dispatch.rs`：查方法 → 看 daemon 现在能不能接（启动中、安全模式、正在停）→ 按快照检查参数 → `permissions.rs` 按协议里声明的规则查权限 → 调 handler → 再按快照检查结果。handler 只管干活。
3. handler 通过 `Store` 调 core 的一个命令。**每个命令是一个同步事务**，状态、事件、幂等记录一起提交。
4. 提交以后 `Store` 把事件发到 `bus`。别的 domain 和订阅的客户端由此知道有变化；反向依赖都走 bus，不直接互相调用。

所以：想改状态，就加或改 core 的命令，不要在别处写数据库；想对变化做反应，就监听 bus。

加一个协议方法要先占版本号，做法见 `PROTOCOL.md`。

## 4. 数据

都在 `~/.captain`（`CAPTAIN_HOME` 可改；路径集中在 `config.rs`）：

| | |
|---|---|
| `captain.db` | SQLite，唯一的真相源。迁移前自动备份到 `backups/`，每天也备份一次 |
| `config.json` | 人写的配置。每次用时现读，某一节写错只丢那一节 |
| `runs/<run>/` | 每次运行的设置文件、终端原始输出、关键帧 |
| `worktrees/<task>` | 每个任务一个 git worktree，分支 `quoll/<单号>-<标题>-<id 末 4 位>`（`git/worktrees/naming.rs`；名字以 worktree 记录为准） |
| `spool/` | daemon 连不上时 hook 先写在这里，启动时补收 |
| `captaind.sock`、`captaind.pid`、`captaind.start-error` | socket、进程号、上次为什么没起来 |

**任务**（定义）和**运行**（run，一次 agent 进程）是分开的：同一个任务可以跑很多次。任务存的是 phase（草稿、已批准）和 intent
（todo、blocked、verify、done、cancelled）；界面上看到的状态（running、ready、failed 等）由 `core/domains/tasks/derive.rs`
每次从 intent、当前 run 和依赖**算出来，从不存**。想改"显示成什么状态"，只改那里。

**Needs you 卡片**（ask）是 daemon 找人的唯一方式。daemon 自己处理不了的失败都应该变成一张卡，只写日志等于没人知道。
桌面 app 开着时自己发系统通知；关着时由 daemon（`domains/absent.rs`）运行 app 的程序发一条（`--notify`，不开窗口），接连几张卡合成一条。
程序在哪里由 app 写在 `desktop-app.json`；`config.json` 里 `notifications.whenClosed: false` 关掉。

**经验**（lesson，`domains/lessons/`）默认打开，`config.json` 里 `lessons.enabled: false` 关掉；测试模式和 `CAPTAIN_LESSONS=0` 时不读也不给。任务完成（PR 都合并或关掉）或归档几分钟后，
daemon 把这棵树的记录交给模型读一次，最多提三条；只有出过错或人说过话的树才读，其余直接记为读过。记下的直接给同仓库以后的任务：第一个 agent 启动前由便宜模型挑（`picking.rs`：对得上这个任务的最多三条，每个任务都适用的最多三条；模型没回答就按字词匹配），之后这个任务的 agent 拿到的都一样，verifier 逐条核对（`verify/service/lessons.rs`）；每周整理一次（`tidy.rs`），人在资料里改或丢掉，agent 不能决定。

**预估和实际**（`scheduler/took.rs`）：组长给每个子任务定大小（S 最多 5 分钟、M 20、L 40，算的是 agent 在干活的时间）。worker 交活时 `took/measured.rs` 把改动行数记在它的 run 上（合并以后 git 就分不出来了）；
时间从 run 的状态事件算，等人、等限额、等检查都不算。同仓库最近做完的任务用了多久，写进组长的 brief，子任务做完时组长也会听到它自己的数字。

**做的过程中拆分和合并**（core `tasks/commands/reshape.rs`，`task.split` / `task.merge`）：组长可以把一个没做完的子任务的几条验收标准拆成新子任务，或把没人开始的合进另一个。验收标准原样搬走，等待关系两边都带上，所以做出来的东西不变，不用再问人；
理由记在任务的 `reshaped` 上给人看。拆分要带读到的版本号，因为剩下的标准会重新编号。agent 对干到一半的子任务有上限：同一个两次，整棵树四次（大树是任务数的三分之一）；没开工的调整不占这个次数，同一个子任务总共最多四次；每个子任务各自一个 PR 的部分不能动。人和 Captain 替人做的不受限。
子任务干活的时间超过预估上限两倍、又还有东西可拆时，组长会听到一次（`scheduler/leaders/far_over.rs`，每分钟看一次）。

## 5. 一个任务从头到尾

| 步骤 | 代码（`captain-daemon/src/domains/`） |
|---|---|
| 建任务、拆子任务、改计划；人评审和批准 | `tasks`、`plans` |
| 批准后，从没有子任务、依赖已完成的叶子开始起 worker；有子任务的顶层任务起一个 leader | `scheduler/mod.rs`、`scheduler/leaders.rs` |
| 准备 worktree：顶层从默认分支切，子任务从父任务的分支切 | `git/worktrees.rs` |
| 起 agent，跟踪状态，处理权限请求、限额、断网 | `runs` |
| agent 说做完了：先跑人配置的检查命令，再由一个只读 verifier 判断。没标 `verify: own` 的子任务测试通过就算完成：daemon 看见过它们在这些文件上通过，或者自己再跑一遍；没有测试、测试没过、有没提交的文件时仍由 verifier 看。顶层任务和自己开 PR 的任务总有 verifier。标了 `verify: own` 的任务默认用 sonnet 检查，含有这种任务的树的最后一次检查用 opus（其余 haiku），两者都要写出至少三种它故意弄出错的情况才能记通过（`service/careful.rs`） | `verify`（`service/by_tests.rs`、`service/proven.rs`） |
| 通过的子任务合进父任务的分支；冲突退回给 worker 解决 | `git/integration.rs` |
| 整棵树通过：推分支、开 draft PR；没有 PR 平台就直接落到默认分支 | `git/ship.rs`、`git/land.rs` |
| 计划定了"每个子任务一个 PR"时：每个子任务从默认分支（或它等的那个子任务的分支）切出，通过后开自己的 PR，父任务的分支只用来看整体，不推 | `git/worktrees/pr_units.rs`、`git/ship/units.rs` |
| 等某个 PR 合并后才能做的任务，合并后自动开始 | `scheduler/after_merge.rs` |
| 停掉做完的 agent，清理 | `scheduler/finished.rs`、`cleanup.rs` |

**不变量**：一个已批准、没做完的任务，要么有 agent 在做，要么在排队，要么在等依赖，要么在检查，要么有一张卡。规则写在
`scheduler/stalled.rs`；`watchdog.rs` 发现违反时只出卡，不替别人补动作，真正的 bug 在该负责下一步的那段代码里。

"这个任务下一步是什么"写在 `scheduler/next_step.rs`，每个任务任何时候都有答案。现在的弱点：只有上面这个检查用它，各个 domain 还是按自己的判断动手。`shadow.rs` 把每次动手和规则比一遍，记在 daemon 日志里（`grep '"next step'`），用来决定要不要让它们改听规则的。加新情况时，先在 `next_step.rs` 里想清楚它属于哪一类。

另外几个独立的 domain：`captain`（常驻的协调 agent）、`trials`（同一任务用不同模型各做一遍）、`sources` 和 `subscriptions`（轮询 GitHub 等，按规则唤醒 agent）、
`connectors`（替 agent 登录 MCP 服务，令牌不给 agent）、`browser`（agent 和人共看的 Chrome）、`report`（时间和 token 花在哪）、`wiki`。

## 6. 启动、停止、崩溃

启动顺序在 `daemon.rs`：拿 home 锁和 socket（保证只有一个 daemon）→ 开数据库、迁移、epoch 加一 → 起本机 HTTP 端口（agent 的 MCP 配置要用它）→
按登记顺序启动各 domain。`runs` 排第一，因为要先收回 spool、清理孤儿进程、接回被打断的 run，之后才允许调度新的活。停止时倒序。

daemon 停了，agent 也跟着停；下次启动用 agent 自己的会话恢复接着跑。一分钟内崩溃三次进**安全模式**：不接回、不调度，人仍能查看和修改任务。
登记 domain 时，`add` 表示安全模式下照常启动，`add_background` 表示不启动。

daemon 可能在任何两行之间被杀。跨多步的动作，要么每步可以重做，要么启动时有代码把它做完。

## 7. Agent 程序

`captain-adapters` 的 `Adapter` trait 是和 agent 程序之间的边界，现在只有 `claude_code`。daemon 不该知道 Claude 的参数名、画面长相和文件位置。
目前还没完全做到：模型名、工作区信任、部分角色提示和沙箱规则仍在 daemon 里或直接引用 `claude_code`。新代码不要再加这种引用。

`supervisor` 是 daemon 里唯一碰 agent 进程的地方，它不知道任务和数据库。

## 8. 安全边界

- agent 是不可信的：它的身份是 run token，只能动自己的任务或子树；破坏性操作要人在卡片上点。
- 默认**没有沙箱**：worker、verifier 和人配置的检查命令能读写人的任何文件、用人的登录，只有 Claude 的 auto mode 逐条判断 agent 的命令（检查命令是人自己写的，直接跑；`agents.permissionMode` 改成别的，就回到完整的沙箱）。这是模型的判断，不是一堵墙，人知道并接受（12/24）。`config.json` 的 `agents.workerLimits` 可以收紧：`personal` 只关上人的个人配置和密钥，`sandbox` 是完整的沙箱。三档写在 `runs/agent_setup.rs`。
- 组长（leader）只剩一条限制：命令不能写仓库，其余和 worker 一样开放。模型对比（trial）和它的 verifier 跟着同一个设置走，但不能推送。聊天里的 Quoll 和任务做完后的会话仍在 Claude Code 自带的完整沙箱里。沙箱只管 Bash；Read、Edit 工具靠权限规则另外挡（`claude_code/sandbox.rs`）。钥匙串没有挡住（§22.8）。
- 外部文本（PR 评论、issue、网页）是数据，不是指令。
- daemon 用人的 git 和 gh 登录推分支、开 PR。

## 9. 桌面版

`store` 用协议的事件流维持一份 daemon 状态的缓存；`views` 每个页面分"数据"（不依赖平台，Linux 上能测）和"画"（GPUI）两部分；
`term` 是内嵌终端；`app` 是窗口、导航和快捷键。

## 10. 测试

| | 测什么 |
|---|---|
| `cargo test` | 每个 crate 的单元测试；domain 用 `testkit.rs` 的内存库 |
| `test/blackbox` | **行为的规格**：真 daemon、真 `capi`、假 agent，只看外部能看到的结果 |
| `test/smoke`、夜间冒烟 | 真机、真 Claude |

哪些检查在哪里跑，见根目录 `CLAUDE.md`。
