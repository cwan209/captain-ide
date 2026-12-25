//! The keys the settings page explains, in page order. Defaults mirror the daemon's
//! (`workspace_config.rs`, `browser/mod.rs`, `runs/agent_setup.rs`, `trials/budget.rs`).
//! A function, not a const: the words follow the app's language.

use super::Row;
use crate::t;

/// Every row at its default.
#[must_use]
pub fn rows() -> Vec<Row> {
    let mut out = agents();
    out.extend(around_agents());
    out.extend(code());
    out.extend(browser());
    out.extend(evals());
    out.extend(lessons());
    out.extend(notifications());
    out
}

fn row(
    group: &'static str,
    key: &'static str,
    [label, note]: [&'static str; 2],
    default: &str,
    example: &'static str,
) -> Row {
    Row {
        key,
        group,
        label,
        note,
        value: default.to_owned(),
        default: true,
        example,
    }
}

fn agents() -> Vec<Row> {
    let g = t!("agent 怎么跑", "How agents run");
    vec![
        row(
            g,
            "agents.permissionMode",
            [
                t!("agent 权限模式", "Agent permission mode"),
                t!(
                    "auto：安全的步骤自己做；acceptEdits：没有规则的步骤都来问你",
                    "auto: safe steps go ahead; acceptEdits: anything without a rule asks you"
                ),
            ],
            "auto",
            r#""agents": { "permissionMode": "auto" }"#,
        ),
        row(
            g,
            "agents.models",
            [
                t!("每个角色用的 AI", "The AI of each role"),
                t!("在这一页最上面选", "Choose at the top of this page"),
            ],
            t!("自动", "Automatic"),
            r#""agents": { "models": { "worker": "sonnet" } }"#,
        ),
        row(
            g,
            "agents.workerLimits",
            [
                t!("worker 的限制", "Worker limits"),
                t!(
                    "auto：Claude 没有沙箱，由它的 auto mode 判断；personal：另外关上你的个人配置和密钥；sandbox：只能写任务目录，其他先问你。Codex 和 Gemini 总在自己的沙箱里",
                    "auto: no sandbox for Claude, its auto mode judges everything; personal: your own settings and keys are closed too; sandbox: outside the task's folder it asks you. Codex and Gemini always work in a sandbox of their own"
                ),
            ],
            "auto",
            r#""agents": { "workerLimits": "auto" }"#,
        ),
        row(
            g,
            "agents.loadUserSettings",
            [
                t!(
                    "读你的 Claude 设置和 skills",
                    "Your Claude settings and skills"
                ),
                t!(
                    "agent 会用你自己装的 skills",
                    "Agents use the skills you installed"
                ),
            ],
            t!("是", "Yes"),
            r#""agents": { "loadUserSettings": true }"#,
        ),
        row(
            g,
            "agents.userMcp",
            [
                t!("用你的 MCP 和连接器", "Use your MCP servers and connectors"),
                t!(
                    "agent 能用你在 Claude 里配的 MCP",
                    "Agents use the MCP servers you set up in Claude"
                ),
            ],
            t!("是", "Yes"),
            r#""agents": { "userMcp": true }"#,
        ),
    ]
}

/// More about the agents: what they are given, how they answer, their terminals.
fn around_agents() -> Vec<Row> {
    let g = t!("agent 怎么跑", "How agents run");
    vec![
        row(
            g,
            "mcp.servers",
            [
                t!("额外的 MCP 服务器", "Extra MCP servers"),
                t!("只给 Quoll 的 agent 用", "Only for Quoll's agents"),
            ],
            t!("无", "None"),
            r#""mcp": { "servers": { "db": { "command": "…" } } }"#,
        ),
        row(
            g,
            "replyStyle",
            [
                t!("回复风格检查", "Reply style check"),
                t!(
                    "Quoll 的回复太长时提醒它写短",
                    "Reminds Quoll when a reply is too long"
                ),
            ],
            t!("默认规则", "default rules"),
            r#""replyStyle": { "maxChars": 1200 }"#,
        ),
        row(
            g,
            "terminal.keyframeEveryMin",
            [
                t!("回放关键帧间隔（分钟）", "Replay keyframe interval (min)"),
                t!(
                    "终端画面多久存一次，0 是不存；改了要重启后台",
                    "How often a terminal's screen is saved, 0 for never; needs a daemon restart"
                ),
            ],
            t!("自动", "automatic"),
            r#""terminal": { "keyframeEveryMin": 5 }"#,
        ),
    ]
}

fn code() -> Vec<Row> {
    let g = t!("代码和分支", "Code and branches");
    vec![
        row(
            g,
            "git.integration",
            [
                t!("子任务分支", "Subtask branches"),
                t!(
                    "tree：合成一个 PR；direct：每个子任务各开一个 PR。开工后不变",
                    "tree: one PR for the whole; direct: one per subtask. Fixed once work starts"
                ),
            ],
            "tree",
            r#""git": { "integration": "tree" }"#,
        ),
        row(
            g,
            "git.pullRequest",
            [
                "PR",
                t!(
                    "draft：做完先开草稿；ready：直接开正式的；off：不开",
                    "draft: opens a draft when done; ready: opens it for review; off: none"
                ),
            ],
            "draft",
            r#""git": { "pullRequest": "draft" }"#,
        ),
        row(
            g,
            "verify.commands",
            [
                t!("验证命令", "Verify commands"),
                t!("每个任务验收前都会跑", "Run before every task is checked"),
            ],
            t!("无", "None"),
            r#""verify": { "commands": ["pnpm verify"] }"#,
        ),
        row(
            g,
            "verify.all",
            [
                t!("全部验收的仓库", "Repositories with every task checked"),
                t!(
                    "这些仓库的新任务，一开始就打开「全部验收」",
                    "New plans there start with “Check every task” on"
                ),
            ],
            t!("无", "None"),
            r#""verify": { "all": ["my-repo"] }"#,
        ),
        row(
            g,
            "setup.auto",
            [
                t!("开工前自动装依赖", "Install worktree dependencies"),
                t!(
                    "新开的工作目录先装好依赖",
                    "A new working folder gets its dependencies first"
                ),
            ],
            t!("是", "Yes"),
            r#""setup": { "auto": true }"#,
        ),
        row(
            g,
            "editor",
            [
                t!("打开代码用的编辑器", "Editor for task code"),
                t!("「在编辑器里打开」用它", "Used by “Open in editor”"),
            ],
            t!(
                "自动（Cursor、Zed、VS Code、JetBrains… 找到的第一个）",
                "auto (first found: Cursor, Zed, VS Code, JetBrains…)"
            ),
            r#""editor": "cursor""#,
        ),
    ]
}

fn browser() -> Vec<Row> {
    let g = t!("浏览器", "Browser");
    vec![
        row(
            g,
            "browser.headed",
            [
                t!("浏览器显示窗口", "Show browser window"),
                t!(
                    "否的话在后台跑，你看不到它",
                    "With No it runs in the background, out of sight"
                ),
            ],
            t!("是", "Yes"),
            r#""browser": { "headed": true }"#,
        ),
        row(
            g,
            "browser.maxRunning",
            [
                t!("同时开几个 Chrome", "Chrome windows at once"),
                t!("每个主任务用一个", "Each main task uses one"),
            ],
            "3",
            r#""browser": { "maxRunning": 3 }"#,
        ),
        row(
            g,
            "browser.idleMinutes",
            [
                t!("Chrome 空闲几分钟关", "Close idle Chrome after (min)"),
                t!("省内存", "Saves memory"),
            ],
            "10",
            r#""browser": { "idleMinutes": 10 }"#,
        ),
    ]
}

fn lessons() -> Vec<Row> {
    vec![row(
        t!("经验", "Lessons"),
        "lessons.enabled",
        [
            t!("从做完的任务里记经验", "Learn from finished tasks"),
            t!(
                "每个任务最多记三条，直接给同仓库以后的任务；不要的在资料里丢掉。每次读记录花几美分",
                "At most three a task, given to later tasks in the same repo; drop what you do not want in the Library. Each reading costs a few cents"
            ),
        ],
        t!("是", "Yes"),
        r#""lessons": { "enabled": false }"#,
    )]
}

fn notifications() -> Vec<Row> {
    vec![row(
        t!("通知", "Notifications"),
        "notifications.whenClosed",
        [
            t!("app 关着时也通知", "Notify while the app is closed"),
            t!(
                "有卡片等你就发一条系统通知，接连几张合成一条",
                "One system notification when cards wait for you; several close together share it"
            ),
        ],
        t!("是", "Yes"),
        r#""notifications": { "whenClosed": true }"#,
    )]
}

fn evals() -> Vec<Row> {
    let g = t!("评测", "Evals");
    vec![
        row(
            g,
            "trials.dailyBudgetUsd",
            [
                t!("评测每日预算 $", "Eval daily budget $"),
                t!(
                    "24 小时内花到这个数就不再开",
                    "No new ones once this much went in 24 hours"
                ),
            ],
            "30",
            r#""trials": { "dailyBudgetUsd": 30 }"#,
        ),
        // Not a per-variant cap (that is the budget split across variants): the most an eval an
        // agent (a leader) starts may cost before it becomes an ask for the person (TECH_DESIGN §21).
        row(
            g,
            "trials.agentMaxBudgetUsd",
            [
                t!("agent 不问你就能开的评测 $", "Agent evals unasked, max $"),
                t!("超过这个数会先来问你", "Above this it asks you first"),
            ],
            "5",
            r#""trials": { "agentMaxBudgetUsd": 5 }"#,
        ),
    ]
}
