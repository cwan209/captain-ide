//! Things only the person can let an agent do.

use super::{Next, Said, between, some};
use crate::store::model::Ask;
use crate::{t, tf};

const OUTSIDE_REPO: &str = "Repository outside the workspace:";
const REPO: &str = "Repository: ";
const GITHUB: &str = "New GitHub repository:";
const NAME: &str = "Repository: ";
const VISIBILITY: &str = "Visibility: ";
const NETWORK: &str = "沙箱拦下了网络访问"; // lang: as-is
const NETWORK_ALLOW: &str = "允许："; // lang: as-is
const NETWORK_HOST: &str = "主机："; // lang: as-is
const BROWSER: &str = "Allow agents to use the shared browser on ";
const BROWSER_END: &str = " for this task tree?";
const TRUST: &str = "Claude has not been trusted in the workspace ";
const TRUST_END: &str = ", so Captain cannot start.";
const TRIAL: &str = "A leader wants to run a trial on task ";
const TRIAL_END: &str = " agents may start alone.";

fn allow() -> &'static str {
    t!("要你允许", "Needs your permission")
}

/// A permission card the daemon files itself. A tool permission's first line is the agent's own
/// description of its command: words that look like the daemon's must never stand in for the
/// command the person allows. The daemon's own cards are about no run, or have a second line no
/// command card has.
pub(super) fn permission(a: &Ask) -> Option<Said> {
    let b = a.body.as_str();
    let second = b.lines().nth(1).unwrap_or_default();
    if b.starts_with(NETWORK) && second.starts_with(NETWORK_ALLOW) {
        return network(b);
    }
    a.run_id.is_none().then(|| repository(b)).flatten()
}

/// A repository outside the workspace, or a new one on GitHub.
fn repository(b: &str) -> Option<Said> {
    if b.starts_with(OUTSIDE_REPO) {
        let repo = field(b, REPO)?;
        return some(
            allow(),
            tf!(
                "让这个任务在 {repo} 里干活。它不在你的工作区里。\n允许：git 会以你的身份在那里运行，包括它的 hooks。拒绝：任务保持原样。",
                "Let this task work in {repo}, which is outside your workspace.\nAllow: git runs there as you, its hooks too. Deny: the task stays as it is."
            ),
            Next::Decide,
        );
    }
    if b.starts_with(GITHUB) {
        let name = field(b, NAME)?;
        let kind = if field(b, VISIBILITY)? == "public" {
            t!("公开", "public")
        } else {
            t!("私有", "private")
        };
        return some(
            allow(),
            tf!(
                "在你的 GitHub 账号下新建{kind}仓库 {name}，并把 main 推上去。\n允许：以后做完的任务会在那里开 PR。拒绝：只留在这台电脑上。",
                "Create the {kind} repository {name} in your GitHub account and push main to it.\nAllow: finished tasks open PRs there. Deny: it stays on this computer only."
            ),
            Next::Decide,
        );
    }
    None
}

fn network(b: &str) -> Option<Said> {
    let host = match field(b, NETWORK_HOST)? {
        "?" => t!(
            "一个不在允许列表里的网站",
            "a site that is not on the allowed list"
        ),
        h => h,
    };
    some(
        allow(),
        tf!(
            "agent 想访问 {host}。\n允许：只对它这一次运行放行，它会自己重试。",
            "The agent wants to reach {host}.\nAllow: for this run only; it tries again by itself."
        ),
        Next::Decide,
    )
}

/// The value of the body's line that starts with `key`: the last such line, which is the daemon's.
fn field<'a>(b: &'a str, key: &str) -> Option<&'a str> {
    b.lines().rev().find_map(|l| l.strip_prefix(key))
}

/// Asked as questions: the daemon reads "yes" in the answer.
pub(super) fn yes_or_no(b: &str) -> Option<Said> {
    if b.starts_with(TRUST) {
        let ws = between(b, TRUST, TRUST_END)?;
        return some(
            allow(),
            tf!(
                "Claude 还没信任 {ws}，所以 Captain 起不来。\n允许：替你信任这个文件夹。",
                "Claude does not trust {ws} yet, so Captain cannot start.\nAllow: trust this folder for you."
            ),
            Next::YesNo,
        );
    }
    if b.starts_with(BROWSER) {
        let host = between(b, BROWSER, BROWSER_END)?;
        return some(
            allow(),
            tf!(
                "让这个任务的 agent 在共享浏览器里操作 {host}。",
                "Let this task's agents use the shared browser on {host}."
            ),
            Next::YesNo,
        );
    }
    if b.starts_with(TRIAL) {
        // "<id> with <models> (verifier <m>) and a budget of $<n>, over the $<cap> agents …"
        let models = between(b, " with ", " (verifier ")?;
        let budget = between(b, " and a budget of ", ", over the ")?;
        let cap = between(b, ", over the ", TRIAL_END)?;
        return some(
            allow(),
            tf!(
                "负责人想用 {models} 各做一遍来比较，预算 {budget}，超过了它能自己花的 {cap}。",
                "The leader wants {models} each to do this task, to compare them. Budget {budget}, above the {cap} it may spend on its own."
            ),
            Next::YesNo,
        );
    }
    None
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;
