# V2 切换手册：Luke 的安装从 TS 换到 Rust

状态：草稿（12/19，线 M）。切换本身要 Luke 点头，这份只写怎么做、演练查到了什么。
依据：[V2-RUST.md](V2-RUST.md) §7。演练工具 `test/migration/rehearse.ts` 和 TS 版代码已在 12/23 删除，切换早已完成；这份只作记录。

## 0. 结论先说

12/19 在 Mac mini 上用 Luke 当时的 `~/.captain`（22 个任务、40 个 run、101 个 ask、216 条 Captain 消息、1337 个事件，
数据库 schema v12）副本演练了一遍：

- **数据完好**：Rust daemon 打开 v12 库，跑完迁移 0013–0016，结果和 TS 跑同样迁移后**逐行一致**（行数、schema、所有只读查询）。
  迁移前自动备份（`backups/captain-v12-premigrate-*.db`）两边都有。
- **查询一致**：TS 和 Rust 在同一份数据上，规范化后只差 3 个方法：`source.list`、`watch.list`、`connector.list` 在 main 上的 Rust 里
  还没实现（PR #214，等 Luke 的安全审查）。另外一处是设计内的：Captain 恢复成真终端（不带 `-p`），见 V2-RUST §5。
- **Captain 能恢复**：两边都用同一个 session（`--resume <id>`，cwd `~/repos`），session 文件在 `~/.claude/projects/-Users-lukewang-repos/`，
  这个目录在 `~/.claude.json` 里已信任（Rust 终端模式的 Captain 需要信任，TS 无头模式不需要）。
- **回退可行，但从 12/19 起要多一步**：上面的演练时 Rust 还没有自己的迁移。M5 模型实验加了第一个 Rust 专有迁移
  `0017_trials`（`trials`、`trial_variants`、`trial_results` 三张表，`runs` 加 `trial_id`、`variant` 两列），TS 会拒绝 v17 的库。
  回退要么还原切换前的备份（切换后的改动丢失），要么先把 0017 摘掉（只丢实验数据），见 §5。
- **没碰真东西**：64 个 git 仓库前后 status/worktree/refs/stash 完全一致；git 只调用过 `rev-parse`，被拒的写操作 0 次；`gh` 0 次；
  Luke 的 daemon 和 Captain 一直在跑，没被打断。

还不能切：§1 的前提 1–3 没满足（#214、Rust 发布包、真机冒烟）。

## 1. 切换前提（全部满足才切）

1. 里程碑 B：黑盒全绿（含 `sources/*`，即 PR #214 合并）+ Rust 真机冒烟通过。
2. Rust 版 `capi daemon install/start/stop/status` 和 `capi doctor` 在 main 上（L4b，#214）。
3. Rust 发布包（线 S）：签名的 macOS arm64 tarball，`install.sh` 能装单文件 `capi`。
4. Luke 的安装先升到 TS 最新版并用一阵（§7 第 1 步），这样切换只换实现，不顺带吃一堆 TS 改动。
5. 本手册的演练在 Luke 当时的数据库副本上再跑一遍，`ts vs rust` 只剩第 4 节列的已知差异。
6. Captain 的工作区在 `~/.claude.json` 里已信任（见 §4.2）。

## 2. 演练怎么做（不碰真安装）

```sh
node test/migration/rehearse.ts --from ~/.captain --out ~/.captain-runs/migration-$(date +%H%M) \
  --plist ~/Library/LaunchAgents/<captain 的 plist> --settle 30
```

它做的事：

- **快照**：只读连接 `VACUUM INTO`，live daemon 照常写；再按白名单拷 `config.json`、`connectors.json`、`skills/`、`captain/`、
  `captain-resume.json`、`snapshots/`、`runs/`（不带 `proc.json`）。**不拷** `secrets/`（OAuth refresh token 会轮换，副本刷新一次就会把
  真安装登出）、`user.key`、网页会话、`worktrees/`（里面的 `.git` 指回真仓库）、`backups/`、安装的二进制、日志、socket、spool。
- **去引用**：副本里所有文本列中的原 home 路径改成副本路径；`runs.pid/pgid/pid_start` 清空。
  **这一步不能省**：两个 daemon 启动时的 reconcile 都会按记录的 pid + 启动时间杀进程，副本里记的正是 Luke 正在跑的 agent 和 Captain。
- **隔离**：假 HOME（只带 `~/.claude.json` 里的信任条目）；`claude` = fake agent 空转并记下 argv 和 cwd；`git` 只放行只读子命令，
  其余记 `REFUSED` 并失败；`gh` 全拒；网页端口关；scheduler、auto PR、auto verify、备份、GitHub 轮询关。
- **三轮**：TS daemon 跑副本 A；Rust daemon 跑副本 B；再用 TS 跑 B（回退）。每轮等 30 秒后用同一个 Rust `capi call` 把只读方法
  （任务树、每个任务的 get/brief/history/commits/verdict/cost/plan/comments、asks、runs、Captain 状态和历史、sources、connectors、
  快照时刻为止的全部事件……）拉一遍，把副本路径、新行的 id 和时间换成占位符后做 diff，写 `report.md`。

## 3. 切换步骤

Luke 现在的安装不是发布包，而是 LaunchAgent `dev.captain.daemon` 直接跑仓库里的 TS：
`node ~/repos/captain-main/packages/daemon/src/main.ts run`（`CAPTAIN_HOME=~/.captain`、`CAPTAIN_WORKSPACE=~/repos`），
`~/.local/bin/capi` 指向 `captain-main/packages/cli/bin/capi`。12/19 它的协议是 1.11.0（main 是 1.18.0），库是 v12。

1. **先升 TS**（§7 第 1 步）：`captain-main` 拉到最新 main，`launchctl kickstart -k gui/$UID/dev.captain.daemon`。
   这一步就会跑 v12→v16 的迁移（自动备份）。用一两天，确认没问题。
2. **当天再演练一次**：§2 的命令，`ts vs rust` 只能剩已知差异（#214 合并后应为 0，加 Captain 终端那条）。
3. **备份**：`capi db backup`（TS daemon 在线备份），记下路径。再 `cp -p ~/Library/LaunchAgents/dev.captain.daemon.plist ~/.captain/backups/`。
4. **停 TS**：`launchctl bootout gui/$UID/dev.captain.daemon`。agent 会停，`captain-resume.json` 记下 Captain 的 session。
5. **装 Rust**：发布包的 `install.sh` 装单文件 `capi`，或从源码 `cargo build --release -p captain-cli`；然后 `capi daemon install`
   （写新的 LaunchAgent，`ProgramArguments = capi daemon run`，环境保留 `CAPTAIN_HOME`、`CAPTAIN_WORKSPACE`）。`~/.local/bin/capi` 指向 Rust 版。
6. **启动后检查**：`capi status`（phase ready）、`capi doctor`、`capi captain status`（应为 terminal、同一个 session）、
   `capi ask list`（被打断的 run 有 interrupted ask）、`capi tui` 里看任务树。
7. **Hooks**：中断的 agent 由 Rust 重新拉起，用新的 settings 文件（在新的 run 目录里），`capi hook` 走 Rust 版；旧 run 目录里的 settings 不再用。

## 4. 演练结果细节

- 快照 3.2 MB；每轮约 115 秒；Rust 和 TS 迁移后的库行数完全相同（asks 101、captain_messages 219、events 1345、runs 41）。
- 两边 reconcile 的动作一样：上一个 daemon 算崩溃（副本里没有干净退出记录），Captain 的 run 标为 interrupted 再 resume。
- fake agent 没有真实 transcript，两边的 resume 都以 "No conversation found" 结束，随后处理也一样（"下一条消息开新会话"）。
  所以**真 Claude 在终端里接着一个由 `-p` 模式写出的 session** 这一点演练没覆盖，要靠真机冒烟（线 S）和切换当天第 6 步看。
- 第一次跑把 `--out` 放在一个很长的目录名下，Rust 拒绝了 105 字节的 `inbox.sock` 路径（macOS 上限 103），TS 不检查。
  真安装的路径约 70 字节，不受影响；脚本现在会提前拒绝过长的 `--out`。
- Luke 的数据里没有 plan、评论、worktree、task 级 repo（`repo` 全空），这几类只在 `seed.ts` 造的数据上比过（一致）。
- 报告和 dump 留在 Mac mini `~/repos/captain-migration-reports/2026-12-19/`（含 Captain 历史原文，没有上传）。

## 4.1 已知差异（切换前可接受的）

| 差异 | 原因 | 处理 |
|---|---|---|
| `source/watch/connector.list` 报 not implemented | #214 未合并 | 切换前提 |
| Captain 恢复在终端里（无 `-p`） | V2-RUST §5 设计 | 接受 |

## 4.2 风险

- **副本上启动 daemon 会杀真进程**：两个实现的 reconcile 都会按库里记录的 pid + 启动时间去杀上一个 daemon 的 agent。
  副本里记的就是正在跑的进程。演练脚本清空了这些列、去掉了 `proc.json`。
  Rust daemon 现在另有一道防护：只对命令行里带着**本 home 下这个 run 目录**的进程发信号（每个 agent 都带 `--settings <runDir>/…`，
  TS 起的也一样，所以真切换时 Rust 仍能收拾 TS 留下的 agent），对不上就记一条 warn、不杀（黑盒 `runs/copied-home`）。
  冻结的 TS daemon 没有这道防护，**用 TS 跑副本前必须先清 pid**。
- **connectors 的 token 不能拷**：refresh token 会轮换，副本刷新一次真安装就要重新登录。脚本不拷 `secrets/`。

## 4. 演练结果

<!-- filled from the Mac mini run -->

## 5. 回退

1. `launchctl bootout gui/$UID/dev.captain.daemon` 停 Rust，删掉它写的 plist（不要用会清数据的卸载命令）。
2. **Rust 没加迁移时**（现在如此）：直接恢复第 3 步备份的 plist，`launchctl bootstrap gui/$UID ~/Library/LaunchAgents/dev.captain.daemon.plist`，
   `~/.local/bin/capi` 指回 TS。切换后产生的数据都保留（演练里 TS 读 Rust 用过的库，结果一致）。
3. **Rust 已有 0017+ 迁移时**（12/19 起如此，0017 = 模型实验）：TS 会拒绝更新的库。两条路：
   - **保留切换后的改动（推荐）**：0017 只新增，摘掉它就回到 v16。daemon 停着时先 `capi db backup` 留一份，然后
     ```sh
     sqlite3 ~/.captain/captain.db "BEGIN;
       DROP TABLE wiki_fts; DROP TABLE links; DROP TABLE artifacts; DROP TABLE wiki_pages;
       ALTER TABLE runs DROP COLUMN trial_id; ALTER TABLE runs DROP COLUMN variant;
       DROP TABLE trial_variants; DROP TABLE trials; DROP TABLE trial_results;
       PRAGMA user_version = 16; COMMIT;"
     ```
     丢的是实验记录（实验分支 `captain/<task>-try-<k>` 留在仓库里）和 0018 的 wiki、产物、链接（wiki 页面先用
     `capi wiki list --json` / `capi wiki show` 导出）。`DROP COLUMN` 要 SQLite 3.35+（macOS 自带的够）。
     以后再加 0019+，这段要跟着补。
   - **整库还原**：把第 3 步的备份拷回 `~/.captain/captain.db`（删掉 `-wal`/`-shm`），切换后的改动会丢。
4. Captain 回到无头模式，用同一个 session resume。
