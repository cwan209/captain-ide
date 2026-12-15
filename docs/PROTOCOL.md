# 协议 v1：冻结与兼容规则

`packages/protocol` 定义 daemon 和客户端（`capi`、桌面版、浏览器版、hook）之间的线上协议。
2026-12-15 起冻结为 **1.0.0**（issue #10，tag `protocol-v1`）。之后只加不改。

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

不变（TECH_DESIGN §7.7）：`hello.protocol` 必须和 daemon 的 `PROTOCOL_VERSION` 完全相等，否则
`reject version_mismatch`。daemon、`capi`、应用来自同一次构建，所以版本号的作用是标出改动的性质，
不是在线兼容矩阵。旧客户端不会连上新 daemon，所以它们读到新 enum 值或新事件类型的情况现在不会发生；
以后若放宽握手（同 major 即可连），客户端得先能容忍这些新增。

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
