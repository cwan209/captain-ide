//! Agents that went quiet, lost their session or have a word for the person.

use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const LEADER_WAITS: &str = " is waiting on you:\n";
const SILENT_RUN: &str = " has shown no activity (no hook signal, no terminal output) for ";
const NOT_STARTED: &str = " has not started its session after ";
const FRESH: &str = " could not resume its session, so ";
const FRESH_FAILED: &str = " could not resume its session, and a fresh start failed too.";
const TRUST_FAILED: &str = " stopped at Claude's trust dialog, and starting it again failed: ";
const TRUST_FAILED_END: &str = " Start it again.";
const UNDELIVERED: &str = "A message could not be delivered safely";
const SOURCE: &str = " keeps failing to poll: ";
const IN_TERMINAL: &str = "The agent is waiting for you in its terminal";
const SAYS: &str = " It says: \"";

pub(super) fn runs(b: &str) -> Option<Said> {
    if b.starts_with("Run ") {
        return run(b);
    }
    if b.starts_with("The leader of \"") && b.contains(LEADER_WAITS) {
        return some(
            t!("问你", "Asks you"),
            b.split_once(LEADER_WAITS)?.1.trim().to_owned(),
            Next::OpenTask,
        );
    }
    if b.starts_with(UNDELIVERED) {
        let text = b.split_once("): ")?.1.trim();
        return some(
            t!("消息没送到", "Message not delivered"),
            tf!(
                "它的终端里正有别的东西，这条消息没有发进去：\n{text}",
                "Something else was open in its terminal, so this message was not sent:\n{text}"
            ),
            Next::OpenTask,
        );
    }
    if b.starts_with(IN_TERMINAL) {
        return waits_in_terminal(b);
    }
    if b.starts_with("Source ") && b.contains(SOURCE) {
        let name = b.strip_prefix("Source ")?.split_once(SOURCE)?.0;
        let why = reason(between(b, SOURCE, "\nCaptain retries")?);
        return some(
            t!("收不到更新", "Updates stopped"),
            tf!(
                "「{name}」一直查询失败：{why}。\nCaptain 会自己再试；和 GitHub 有关的，多半是 gh 需要重新登录。",
                "“{name}” keeps failing: {why}.\nCaptain retries by itself. If it is about GitHub, gh most likely needs you to sign in again."
            ),
            Next::OpenTask,
        );
    }
    None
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
        format!("{what}{said}"),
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
    if b.contains(FRESH_FAILED) {
        return some(
            lost,
            t!(
                "agent 的会话接不上，重新开也失败了。",
                "The agent's session could not be picked up, and a new one did not start either."
            )
            .to_owned(),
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
