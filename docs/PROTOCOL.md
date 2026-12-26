# 协议 v1：冻结与兼容规则

`packages/protocol` 定义 daemon 和客户端（`capi`、桌面版、hook）之间的线上协议。
2026-12-15 起冻结为 **1.0.0**（issue #10，tag `protocol-v1`）。之后只加不改。
1.1.0（12/16）：加 `source.pr`。
1.11.0（12/17）：加 `run.keyframes`、`run.keyframe`（回放关键帧，TECH_DESIGN §5.3），`db.backup`、`db.backups`（DB 备份，§5.7）。
1.15.0（12/17）：加 `plan.check`、`plan.finding`、`plan.checked`（人拆的计划由只读 reviewer 检查，#109，TECH_DESIGN §12）。
1.16.0（12/17）：`plan.finding` 的 kind 加 `order`（计划正文或 brief 写了先后顺序，但没有依赖保证，#109 跟进）。
1.17.0（12/17）：`task.delete` 结果加可选 `repo`、`dir`（dry-run 显示树在哪个仓库或目录，#183）。
1.26.0（12/20）：`attach` 加可选 `credit`，终端帧加 `credit`(8)：客户端按解析进度还额度，额度用完 daemon 不再排队输出，还额度后只发一个最新的 `snapshot`（桌面版慢面板只看最新画面）。
1.51.0（12/23）：`plan.approve` 加可选 `seen`（批准的人看到的计划：正文版本、每个任务的版本、依赖）。有一项变了就不批准：`conflict`，`data.changed` 写明变了什么。不带它的客户端照旧只比 `expectVersion`。
1.52.0（12/23）：加 `browser.press`（按一个有名字的键，可带 `shift`）和 `browser.resize`（标签页的宽和高，CSS 像素）。权限同 `browser.click`。
1.73.0（12/25）：加 `plan.setMockup`（`capi plan mockup`：计划里网页的样子，一个自带样式和脚本的 HTML 文件，每页一个 `#名字`；不需要时写 `without` 说为什么）和 `plan.mockupFile`（文件在哪里）。`plan` 加可选 `mockup`，算在计划的 `version` 里，所以批准的就是看到的那一版。decision 和它的选项加可选 `page`（选这个会是什么样子，指 mockup 的一页）。
1.93.0（12/26）：新方法 `task.handOn`（`capi task hand-on`）：任务做完之前，把已提交的部分合进后面任务的起点，等它的任务可以先开工；依赖关系多一个 `handedOn`。
1.91.0（12/26）：加 `task.split`（把一个没做完的子任务的几条验收条件变成旁边的一个新任务）和 `task.merge`（把一个还没人做的子任务并进旁边的一个）。条件原样搬过去，等它的任务跟着改。任务加可选 `reshaped`：从哪拆出来、拆出了什么、并进了什么、为什么。组长在自己的树里能用，有次数上限。
1.90.0（12/26）：计划的 `parts` 可以带 `browserHosts`（最多 5 个域名）：agent 要在共用浏览器里操作的外部网站。人批准计划时，它们对这棵任务树一起放行，不再中途来问；不是人自己批准的计划不放行

1.92.0（12/26）：加 `task.pushToPr`（`capi task push-to-pr <task> <PR 的地址>`）：任务要改的是人自己的、已经开着的 PR 时，把任务的提交推到那个 PR 的分支上。只快进，不强推；人的原话（或人批准过的任务文字）里要点名这个 PR；fork 来的 PR、默认分支、期间别人又推过的分支都拒绝，并说明该怎么问人。
1.89.0（12/26）：`agents.list` 和 `agents.choose` 的程序多一个 `gemini`（通过 Antigravity CLI `agy` 运行）。现在只能当 worker；不会自动选中，要人选。
1.88.0（12/26）：加 `captain.mergeWhenDone`（`capi captain merge-when-done <task>`）：人说过「做完直接合并」的那一个任务，由 Quoll 带着人的原话记下来，daemon 核对是不是人说的、有没有条件；`off` 取消，`notAbout` 说明后来的某句话讲的是别的事。只有 Quoll 能调用。
1.86.0（12/26）：`browser.check` 的每个尺寸加可选 `sidewaysInside`：看得见、但在自己的框里横着滚或被切掉的元素（比如表格的最后一列），和差多少像素。轮播图和代码块是故意的，所以只当事实说，不算错。
1.85.0（12/25）：加 `browser.do`（在一个标签页里连续做几步，每步按人看到的名字找元素：`click Save`、`type Email = …`、`see Saved`；自己等，第一步失败就停）。verifier 也能用它。
1.84.0（12/25）：加 `browser.check`（一次看完一个网页：按每个尺寸重新打开，等它安静下来，把整页从上到下存成几张图，并说出问题：控制台报错、没加载出来的图、能横着滚多少；带 `mockup` 时看的是计划里的 mockup，不需要服务器）。verifier 也能用它，也能 `browser.open` 和 `browser.close`。
1.81.0（12/25）：经验多一种 `kind`：`script`（做完的任务里反复出现、可以换成脚本的步骤）。次数、时间和花费由规则从记录里数，够多了才问一次模型；不发给 agent，由人把它变成任务，或者丢掉。
1.82.0（12/25）：加 `agents.list`（这台电脑上 Claude 和 Codex 装没装、登没登录，leader、worker、verifier 各用什么模型、现在能用哪个程序）和 `agents.choose`（给一个角色选模型：模型名、`claude`、`codex`，或 `auto` 交给 Quoll；写进 `config.json` 的 `agents.models`）。只有人能调用。1.77.0 到 1.81.0 留给别的 PR。
1.76.0（12/25）：加 `task.improve`（从同一个仓库的任务里找出最多 3 个可以改进的地方：先看人被叫回来几次，再看时间，最后看 token；数字由规则从记录里数，模型只判断哪些值得改）。只有人和 Captain 能调用；带 `saved` 时只读上次的结果，不问模型。
1.75.0（12/25）：评论可以落在 mockup 上：`comment.add` 的 `field` 加 `mockup`，加可选 `spot`（哪一页、哪个元素、元素里的哪一点、当时多宽、看的是哪一版），评论的 thread 也带 `spot`。1.74.0 留给 `report.improve`。
1.72.0（12/24）：`captain.say` 加可选 `prList`：这条消息是等人处理的 PR 的完整清单，取代上一张。聊天记录里多一行 `event`：`pr-list <新消息 id> <旧消息 id>`，客户端不再显示旧的那条。
1.71.0（12/24）：`ask.create` 和 ask 加可选 `goesOnWith`：提问的 agent 不等回答，先按这个选项（必须是 `options` 之一）做下去。任务完成后这张卡仍然开着，可以回答；回答不一样时，活会改过来。
1.70.0（12/24）：经验每周自动整理一次。`LessonState` 加 `removed`（`lesson.list` 只在 `state: removed` 时列出，`lesson.keep` 恢复），实体加可选 `byPerson`、`removedWhy`，事件加 `lesson.removed`。
1.69.0（12/24）：`lesson.list` 加可选 `givenTo`（这个任务的 agent 拿到的那几条经验）。经验从这版起默认留下，`proposed` 只剩以前等人决定的。
1.68.0（12/24）：加 `captain.readPr`（Captain 自己读一个 PR 的标题、说明、文件、评论，带 `diff` 时还有代码，用来回答人的问题，不建任务）。只有 Captain 能调用，什么都不改；太长的部分会截断，`cut` 写明是哪些。
1.67.0（12/24）：加 `run.steps`（agent 说了什么、跑了什么：每条命令的起止时间、退出码和输出的结尾，verifier 和 worker 都一样）。`capi run log` 不带 `--offset`、`--limit`、`--json` 时把它印成文字。
1.66.0（12/24）：加 `verdict.checks`（验收命令和它们打印的内容：正在跑的，或带 `runId` 时某个验收 agent 之前跑过的，或让某个 worker 返工的那一轮；输出只留末尾），只读。
1.63.0（12/24）：加 `captain.pr`（人在聊天里明确要求的一件 PR 小事：approve、merge、close、留言、加标签，Captain 直接做，不建任务）。只有 Captain 能调用；`words` 是人说的原话，daemon 自己核对那句话是人最近说的（或人在点名这个 PR 的卡片上的回答），说的就是这个动作和这个 PR，否则拒绝。每句话只算一次，做了什么在聊天里有一行。
1.56.0（12/24）：加 `lesson.list`、`lesson.keep`、`lesson.drop`（做完的任务里得出的经验，只有人能留下或丢掉，留下的才给同仓库后来的任务），实体 `lesson` 和它的三个事件；`task.delete` 加可选 `dropLessons`，结果加可选 `lessons`（留下的经验有几条）。
1.54.0（12/24）：`plan.setParts` 的 `parts` 加可选 `background`（现在怎样、为什么要改）；decision 加可选 `question`（要决定什么）、`background`（没看过别的内容的人要知道什么才能选）、`details` 和 `alternatives`（最多 3 个别的选项）。每个选项回答同样的几件事：`does`、`pros`、`cons`、`effort`、`changes`，页面才能并排比较。`alternatives` 和旧的 `alternative` 二选一。
1.53.0（12/23）：`browser.click` 加可选 `dialog`（`accept`：这一次点击弹出的确认框答「确定」，不写就是「取消」），结果加可选 `dialog`（弹了什么、怎么答的）。加 `browser.upload`（给网页选文件）。agent 只能在本机网页上用这两样，只能传自己任务文件夹里的文件。权限同 `browser.click`。
1.61.0（12/24）：`plan.setParts` 的 `parts` 加可选 `opening`（任务之前的介绍）：`problem`（出了什么问题、为什么要紧）、`today` 和 `after`（现在怎样、改完怎样，各有 `text` 和可选的 Mermaid `drawing`）、`approach`（分几部分、什么顺序）、`leftOut`（故意不做的）。decision 加可选 `task`（这个决定属于哪个部分或小任务）。
1.59.0（12/24）：run 加可选 `activity`（agent 现在在做什么，从它用的工具看出来：`coding` 写代码、`testing` 跑测试、`debugging` 测试没过、还没改、`reading` 看代码；看不出来就没有），变了发事件 `run.activity_changed`。只在内存里，daemon 重启后等下一次工具调用才有。
1.58.0（12/24）：`task.addDep` 加可选 `untilMerged`（等前一个任务的 PR 被合并，不只是做完；之后已批准的后一个任务自己开工）。依赖加可选 `untilMerged`：`true` 还在等，`false` 已合并，没有这个字段就是做完即可。
1.57.0（12/24）：加 `task.mergePr`（合并任务的 PR，用 GitHub 上那个仓库默认的合并方式，可带 `headSha`：人看到的提交，变了就不合并）和 `task.readyPr`（把草稿 PR 标成 ready for review）。只有人能调用，agent 不行；`task.mergePr` 不能撤销，要 `confirmed`。
1.50.0（12/23）：ask 加可选 `reason`（daemon 出这张卡的原因，固定代码，例如 `merge_conflict`；程序认卡片看它，不再匹配正文的英文）。没有代码的旧卡和 agent 自己提的问题没有这个字段；不认识的代码当作没有。
1.49.0（12/23）：加 `task.prs`（一个任务和它下面所有任务的 PR：标题、状态，以及 Quoll 正在为它做什么；没推上去的也在里面，§12）。
1.48.0（12/23）：加 `task.result`（任务的 agent 收尾时写的话，加每个直接子任务的一小段，给桌面版「结果」页用）。
1.47.0（12/23）：`comment.review` 的每条评论加可选 `prefix`、`suffix`（那几行的上下文，用来分清重复的代码，§5.5）。
1.42.0（12/22）：加 `comment.review`（在任务的 diff 上写评论），评论线程的 `field` 加 `code`，线程加可选 `code`（文件、新旧侧、行号，§5.5）。
1.46.0（12/23）：`task.update`（取消时）和 `task.delete` 的结果加可选 `stillShips`：子任务的改动已经合进父任务的分支、仍会一起交付，以及撤掉它的命令。
1.44.0（12/23）：加 `plan.setParts`（`capi plan write`，计划分成目标、决定、风险几部分交，可带代码片段，§5.5），`plan` 加可选 `parts`。

## 冻结的范围

快照文件 `packages/protocol/api/<版本>.json` 由 `protocolSurface()`（`src/compat.ts`）生成，
里面有的就是承诺：

- **方法表**：每个方法的名字、params 和 result 的 schema、`mutates`、`destructive`、权限规则、
  CLI 形状（命令路径、位置参数、`--x-file` 参数、别名）。CLI 的 flag 名由参数名推出，所以参数名也冻结。
- **事件**：事件类型、实体种类、事件信封（`seq ts actor type entity entityId payload cmdId`）。
- **控制帧**：`hello/req/sub/unsub/attach` 和 `welcome/reject/res/evt/lagged`。
- **终端二进制帧**的类型编号、**错误码**和对应的退出码、**id 前缀**。

不在承诺里：

- **事件的 `payload` 内容**。信封是冻结的，payload 仍是松散的 `Record<string, unknown>`。
  要权威状态就用 `get`/`tree`/`list` 读实体；payload 只用来显示和增量刷新。以后要给某个事件定型，
  按新增处理（加 schema，不改已有字段的含义）。
- `system.clockAdvance`：测试 daemon 专用。
- 包内部的东西：`AgentEvent`、adapter 的 `LaunchPlan`/`SendAction`、`Transport` 接口、CSP、
  run 状态转换表。它们只在同一次构建的包之间用，照常改。
- `summary`、`examples` 这类说明文字。

## 版本号

semver，`PROTOCOL_VERSION`（`src/version.ts`）。

- **minor**（1.0 → 1.1）：只有新增。新方法；新的**可选**参数；result 里的新字段；enum 的新值；
  union 的新分支（输出侧）；新事件类型；新错误码；新的权限行（给原来没有权限的调用方）。
- **major**（1 → 2）：任何会让照旧版写的调用方出错的改动。删或改名方法、参数、字段；改类型；
  可选参数变必填；输出字段变可选或可为 null；收紧长度、范围、正则；删 enum 值；改已有调用方的权限；
  非 destructive 变 destructive；改 CLI 命令路径或位置参数。**major 改动单独开 PR**，由 Luke 点头。
- **patch**：协议形状没变（只改说明、修实现）。不需要新快照。

## 握手

daemon 接受**同一 major** 的客户端（`isCompatibleProtocol`，`src/version.ts`），更旧或更新的 minor 都行；
不同 major 或不是版本号的，回 `reject version_mismatch`。Luke 12/15 定，改了 TECH_DESIGN §7.7 原来的“必须完全相等”。

为什么：升级时 `capi` 已换成新版、daemon 还在 drain，正在跑的 agent 的 hook 用新 `capi` 发 `run.signal`。
完全相等会被拒，信号丢掉（hook 对被拒的不写 spool）。同一 major 只加不改，所以：

- 旧客户端连新 daemon：它调用的方法都还在，参数照旧有效。
  例外：浏览器版 12/24 删除，`web.*` 还列在快照里，调用一律返回 `not_found`。
- 新客户端连旧 daemon：调到旧 daemon 没有的方法时得到 `usage`（unknown method），其余照常。
- 读输出的一方可能看到不认识的东西（新事件类型、新 enum 值、新帧类型）。桌面版遇到解析不了的帧
  和事件直接忽略；`capi` 不订阅事件。方法结果里多出不认识的字段，桌面版也忽略
  （`Api::check_answer`）。方法结果里出现新 enum 值时，旧 UI 的那次调用会报错，
  这种情况由 buildHash 不同触发的“重启 daemon / 刷新页面”解决（§7.7 原有机制，没变）。

buildHash 仍然照旧上报，不拒绝。

## 改协议的步骤

1. 改 `packages/protocol`。
2. 新增：`PROTOCOL_VERSION` 升 minor。破坏性：升 major，单独 PR。
3. `pnpm protocol:api`：写 `api/<新版本>.json` 和 `api/index.ts`。同一 major 内如果有破坏性改动，
   它会列出来并拒绝写。
4. `pnpm verify`。

## 检查

- `packages/protocol/test/compat.test.ts`：当前代码必须等于当前版本的快照（改了协议却没升版本就失败）；
  同一 major 内每个快照相对前一个只能新增（`breakingChanges()`）。
- CI（`checks` 任务）：已有的快照文件不许修改或删除，只能新增。
