//! Agents that went quiet, lost their session or have a word for the person.

use super::start::cause;
use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const LEADER_WAITS: &str = " is waiting on you:\n";
const SILENT_RUN: &str = " has shown no activity (no hook signal, no terminal output) for ";
const NOT_STARTED: &str = " has not started its session after ";
const FRESH: &str = " could not resume its session, so ";
const MANY_FRESH: &str = " agents could not resume their sessions, so each started a fresh one from its task brief. Earlier conversations are not in their context:\n";
const FRESH_FAILED: &str = " could not resume its session, and a fresh start failed too";
const TRUST_FAILED: &str = " stopped at Claude's trust dialog, and starting it again failed: ";
const TRUST_FAILED_END: &str = " Start it again.";
const NOT_TRUSTED: &str = "Claude has not been trusted in ";
const NOT_TRUSTED_END: &str = ". Open `claude` there once";
const TRUST_OPEN: &str = "Claude is showing its workspace trust dialog in ";
const TRUST_OPEN_END: &str = ". Quoll does not answer it";
const UNDELIVERED: &str = "A message could not be delivered safely";
/// What the daemon adds to the person's words for the chat agent (`captain/digest.rs`).
const FOR_QUOLL: &str = "\n\n[system] The task list as it is now";
const BY_ITSELF: &str = "the message goes by itself once that is closed";
const SOURCE: &str = " keeps failing to poll: ";
const IN_TERMINAL: &str = "The agent is waiting for you in its terminal";
const SAYS: &str = " It says: \"";
const ANSWER_ONCE: &str =
    "Claude keeps the answer for this repository: later agents do not ask again.";
/// After the name of another program.
const ASKED_ONCE: &str = " keeps the answer: later agents do not ask again.";
pub(super) const TOO_OLD: &str =
    "This Claude Code is most likely too old for Quoll: update it (`claude update`).";
const FIX_FILE: &str = "Every agent stops here until that file is fixed.";

const BAD_MODEL: &str = "Claude cannot use the model \"";
const FAILED_TURN: &str = "Claude stopped with an error on \"";
const TRIES_AGAIN: &str = "Quoll has it go on by itself once ";
const NO_START_ON: &str = "The task could not start again on the model \"";
const CLAUDE_SAYS: &str = "\nClaude says: ";

/// An agent whose turn an API error ended, and what came of changing its model.
fn failed_turn(b: &str) -> Option<Said> {
    let failed = t!("运行出错", "Run failed");
    if let Some(rest) = b.strip_prefix(BAD_MODEL) {
        let (model, rest) = rest.split_once('"')?;
        if rest.starts_with(" to verify ") {
            return some(
                failed,
                tf!(
                    "验收用的模型「{model}」用不了：没有这个模型，或者你的账号没有权限。停掉这次验收，换个模型再验收一次。",
                    "The verifier's model “{model}” cannot be used: there is no such model, or your account may not use it. Stop this check and verify again with another model."
                ),
                Next::OpenTask,
            );
        }
        return some(
            t!("模型用不了", "Unknown model"),
            tf!(
                "模型「{model}」用不了：没有这个模型，或者你的账号没有权限。选一个，任务会换成它重新开始。",
                "The model “{model}” cannot be used: there is no such model, or your account may not use it. Choose one, and the task starts again on it."
            ),
            Next::Choose,
        );
    }
    if b.starts_with(FAILED_TURN) {
        let said = b.split_once(CLAUDE_SAYS)?.1.trim();
        if b.contains(TRIES_AGAIN) {
            return some(
                failed,
                tf!(
                    "Claude 的服务器连不上或太忙，它停下了。Quoll 会隔一会儿让它再试，恢复后自己接着做。想现在就试，给它留句话。\n{said}",
                    "Claude's servers cannot be reached or are too busy, so it stopped. Quoll has it try again every now and then, and it goes on by itself once they answer. To try right now, leave it a note.\n{said}"
                ),
                Next::OpenTask,
            );
        }
        return some(
            failed,
            tf!(
                "Claude 出错停下了。问题解决后，给它留句话，它就接着做。\n{said}",
                "Claude stopped with an error. Once the cause is gone, leave it a note and it goes on.\n{said}"
            ),
            Next::OpenTask,
        );
    }
    let (model, rest) = b.strip_prefix(NO_START_ON)?.split_once("\": ")?;
    let why = reason(rest.split_once(". Start it by hand.")?.0);
    some(
        t!("需要重新启动", "Needs a restart"),
        tf!(
            "模型已经换成「{model}」，但重新启动时失败了：{why}。",
            "The model is now “{model}”, but starting again failed: {why}."
        ),
        Next::Start { leader: false },
    )
}

/// Claude does not trust the folder an agent is to work in, and Quoll does not answer for the person.
fn untrusted(b: &str) -> Option<Said> {
    let label = t!("Claude 不信任这个文件夹", "Folder not trusted");
    if b.starts_with(TRUST_OPEN) {
        let folder = between(b, TRUST_OPEN, TRUST_OPEN_END)?;
        return some(
            label,
            tf!(
                "Claude 在问要不要信任这个文件夹，agent 在等：\n`{folder}`\n到它的终端里选。",
                "Claude asks whether to trust this folder, and the agent waits:\n`{folder}`\nChoose in its terminal."
            ),
            Next::Terminal,
        );
    }
    // Quoll's own workspace is `access`, with a button that trusts it.
    let (folder, _) = b.strip_prefix(NOT_TRUSTED)?.split_once(NOT_TRUSTED_END)?;
    some(
        label,
        tf!(
            "Claude 还没信任这个文件夹，agent 没有启动：\n`{folder}`\n在终端里到那里打开一次 claude，选 Yes, I trust this folder，再重新开始。",
            "Claude has not been trusted in this folder, so the agent did not start:\n`{folder}`\nOpen claude there once in a terminal, choose Yes, I trust this folder, then start again."
        ),
        Next::Start { leader: false },
    )
}

pub(super) fn runs(b: &str) -> Option<Said> {
    if let Some(s) = untrusted(b) {
        return Some(s);
    }
    if let Some(s) = failed_turn(b) {
        return Some(s);
    }
    if b.starts_with("Run ") {
        return run(b);
    }
    if let Some((n, tasks)) = b.split_once(MANY_FRESH) {
        // Each line ends in the task's id, which only agents use.
        let tasks: Vec<&str> = tasks
            .lines()
            .map(|l| l.rsplit_once(" (t_").map_or(l, |(title, _)| title))
            .collect();
        let tasks = tasks.join("\n");
        return some(
            t!("换了新会话", "New session"),
            tf!(
                "Quoll 重启后，{n} 个 agent 的会话接不上，已经按任务说明重新开始。之前的对话它们不记得了，说过的要求可能要再说一遍。\n{tasks}",
                "After Quoll restarted, {n} agents could not pick up their sessions and started again from their briefs. They do not remember the earlier conversations; repeat anything you told them there.\n{tasks}"
            ),
            Next::Read,
        );
    }
    if b.starts_with("The leader of \"") && b.contains(LEADER_WAITS) {
        return some(
            t!("问你", "Asks you"),
            b.split_once(LEADER_WAITS)?.1.trim().to_owned(),
            Next::OpenTask,
        );
    }
    if b.starts_with(UNDELIVERED) {
        let (why, text) = b.split_once("): ")?;
        let text = text.split_once(FOR_QUOLL).map_or(text, |(said, _)| said);
        let lines: Vec<String> = text.trim().lines().map(|l| format!("> {l}")).collect();
        let text = lines.join("\n");
        // Who does not know that it goes by itself sends it twice (12/23).
        let said = if why.contains(BY_ITSELF) {
            t!(
                "它的终端里正开着别的东西，关掉后这条消息会自动送到。",
                "Something else is open in its terminal. Close that and this message goes by itself."
            )
        } else {
            t!(
                "它当时没在等输入，这条消息没有发进去，要重新发。",
                "It was not waiting for input, so this message was not sent. Send it again."
            )
        };
        return some(
            t!("消息没送到", "Message not delivered"),
            format!("{said}\n{text}"),
            Next::OpenTask,
        );
    }
    if b.starts_with(IN_TERMINAL) {
        return waits_in_terminal(b);
    }
    if b.starts_with("Source ") && b.contains(SOURCE) {
        let name = b.strip_prefix("Source ")?.split_once(SOURCE)?.0;
        let why = reason(between(b, SOURCE, "\nQuoll retries")?);
        return some(
            t!("收不到更新", "Updates stopped"),
            tf!(
                "「{name}」一直查询失败：{why}。\nQuoll 会自己再试；和 GitHub 有关的，多半是 gh 需要重新登录。",
                "“{name}” keeps failing: {why}.\nQuoll retries by itself. If it is about GitHub, gh most likely needs you to sign in again."
            ),
            Next::OpenTask,
        );
    }
    None
}

pub(super) fn too_old() -> &'static str {
    t!(
        "\n多半是 Claude Code 太旧了：在终端里运行 `claude update` 升级，再重新开始这个任务。",
        "\nThis Claude Code is most likely too old: update it with `claude update` in a terminal, then start the task again."
    )
}

/// Blocked on a dialog no hook told the daemon about.
pub(super) fn waits_in_terminal(b: &str) -> Option<Said> {
    // One line: a command card goes on below its first line, and the command must show.
    let rest = b
        .strip_prefix(IN_TERMINAL)
        .filter(|r| !r.contains("\n\n"))?;
    let said = rest
        .split_once(SAYS)
        .and_then(|(_, s)| s.rsplit_once('"'))
        .map(|(s, _)| format!("\n{s}"))
        .unwrap_or_default();
    let then = if rest.ends_with(ANSWER_ONCE) {
        t!(
            "\n只用回答一次：Claude 会为这个仓库记住，以后的 agent 不再问。",
            "\nOnce is enough: Claude keeps the answer for this repository, and later agents do not ask."
        )
    } else if rest.ends_with(ASKED_ONCE) {
        t!(
            "\n只用回答一次，以后的 agent 不再问。",
            "\nOnce is enough: later agents do not ask."
        )
    } else if rest.ends_with(TOO_OLD) {
        too_old()
    } else if rest.ends_with(FIX_FILE) {
        t!(
            "\n这个文件修好之前，每个 agent 都会停在这里。",
            "\nEvery agent stops here until that file is fixed."
        )
    } else {
        ""
    };
    let what = if rest.starts_with(", to sign in again") {
        t!(
            "Claude 要你重新登录，在它的终端里等着。",
            "Claude needs you to sign in again and waits in its terminal."
        )
    } else if rest.starts_with(", to allow something") {
        t!(
            "它要你允许一件事，在它的终端里等着。",
            "It needs you to allow something and waits in its terminal."
        )
    } else {
        t!(
            "它在终端里问了你一个问题，等你回答。",
            "It asked you something in its terminal and waits for the answer."
        )
    };
    some(
        t!("去终端回答", "Waits in its terminal"),
        format!("{what}{said}{then}"),
        Next::Terminal,
    )
}

fn run(b: &str) -> Option<Said> {
    let quiet = t!("没动静了", "Gone quiet");
    let lost = t!("需要重新启动", "Needs a restart");
    if let Some(mins) = between(b, SILENT_RUN, " min") {
        return some(
            quiet,
            tf!(
                "agent 已经 {mins} 分钟没有任何动静。去它的终端看看，或者给它留句话。",
                "The agent has done nothing for {mins} min. Look at its terminal, or leave it a note."
            ),
            Next::OpenTask,
        );
    }
    if let Some(mins) = between(b, NOT_STARTED, " min") {
        return some(
            quiet,
            tf!(
                "agent 启动 {mins} 分钟了还没开始，终端里可能有个对话框在等你。",
                "The agent has not begun {mins} min after it started; a dialog may be waiting in its terminal."
            ),
            Next::OpenTask,
        );
    }
    if let Some((_, why)) = b.split_once(FRESH_FAILED) {
        // Daemons before 12/24 gave no reason.
        let why = why
            .strip_prefix(": ")
            .and_then(|w| w.split_once(" Start it again"));
        let (why, how) = why.map_or_else(Default::default, |(w, _)| cause(w));
        let colon = if why.is_empty() { "" } else { t!("：", ": ") };
        let how = how.map_or_else(String::new, |h| format!("\n{h}"));
        return some(
            lost,
            tf!(
                "agent 的会话接不上，重新开也失败了{colon}{why}。{how}",
                "The agent's session could not be picked up, and a new one did not start either{colon}{why}.{how}"
            ),
            Next::Start { leader: false },
        );
    }
    if b.contains(FRESH) {
        return some(
            t!("换了新会话", "New session"),
            t!(
                "agent 的会话接不上，已经按任务说明重新开始。之前的对话它不记得了，说过的要求可能要再说一遍。",
                "The agent's session could not be picked up, so a new one started from the brief. It does not remember the earlier conversation; repeat anything you told it there."
            )
            .to_owned(),
            Next::OpenTask,
        );
    }
    let why = reason(between(b, TRUST_FAILED, TRUST_FAILED_END)?);
    some(
        lost,
        tf!(
            "agent 停在 Claude 的信任提示上，再启动时失败了：{why}。",
            "The agent stopped at Claude's trust prompt, and starting it again failed: {why}."
        ),
        Next::Start { leader: false },
    )
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
