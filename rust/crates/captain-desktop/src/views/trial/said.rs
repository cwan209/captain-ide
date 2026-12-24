//! What Captain itself wrote where a version's report stands, in the app's language: the daemon
//! writes it in English, and the page showed it as it came (12/23).

use captain_protocol::renamed;

use crate::views::asks::daemon_text::stray;
use crate::{t, tf};

const NO_VERDICT: &str = "the verifier ended without a verdict";
const CHANGED: &str = "the worktree changed while it was judged; the verdict was thrown away";
const NOT_LOOKED_AT: &str = "Nothing was checked: ";
const REPO: &str = "the repository ";
const GONE: &str = " was moved away or deleted";
const KEPT: &str = "; what was undone is on branch ";

/// The report as this app says it; a verifier's own words stay as they are.
#[must_use]
pub fn in_our_words(report: &str) -> String {
    ours(report).unwrap_or_else(|| report.to_owned())
}

fn ours(report: &str) -> Option<String> {
    if let Some(rest) = renamed(report).strip_prefix("Quoll restarted while this variant ran") {
        let said = t!(
            "做到一半时 Quoll 后台重启了，没能接着做",
            "Quoll restarted while this one was working, and it could not go on"
        );
        return Some(match rest.strip_prefix(", and it could not go on: ") {
            Some(why) => tf!("{said}：{why}", "{said}: {why}"),
            None => said.into(),
        });
    }
    if report.starts_with("the variant changed nothing") {
        return Some(t!("什么都没改", "It changed nothing").into());
    }
    if let Some(why) = report.strip_prefix("the worker could not start: ") {
        return Some(tf!(
            "agent 没能启动：{why}",
            "The agent could not start: {why}"
        ));
    }
    if let Some(why) = report.strip_prefix("the verifier could not start: ") {
        return Some(tf!(
            "验收没能启动：{why}",
            "The verifier could not start: {why}"
        ));
    }
    if let Some(rest) = report.strip_prefix(NO_VERDICT) {
        return Some(match rest.strip_prefix(": ") {
            Some(why) => tf!(
                "验收没给出结论：{why}",
                "The verifier ended without a verdict: {why}"
            ),
            None => t!("验收没给出结论", "The verifier ended without a verdict").into(),
        });
    }
    if let Some(why) = report.strip_prefix(NOT_LOOKED_AT) {
        let known = why.split_once(". ").map_or(why, |(first, _)| first);
        let why = why
            .strip_prefix(REPO)
            .and_then(|r| r.strip_suffix(GONE))
            .map(|repo| {
                tf!(
                    "仓库 {repo} 被移走或删掉了",
                    "the repository {repo} was moved away or deleted"
                )
            })
            .or_else(|| stray(known))
            .unwrap_or_else(|| why.to_owned());
        return Some(tf!("没有验收：{why}", "Not checked: {why}"));
    }
    let rest = report.strip_prefix(CHANGED)?;
    let said = t!(
        "验收时文件被改动过，这次结论作废",
        "The files changed while they were judged, so the verdict does not count"
    );
    Some(match rest.strip_prefix(KEPT) {
        Some(branch) => tf!(
            "{said}；撤掉的改动在分支 {branch}",
            "{said}; what was undone is on branch {branch}"
        ),
        None => said.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::in_our_words;

    #[test]
    fn the_daemons_reasons_are_said_in_the_apps_language() {
        for (daemon, app) in [
            (
                "Quoll restarted while this variant ran, and it could not go on: its task is archived",
                "做到一半时 Quoll 后台重启了，没能接着做：its task is archived",
            ),
            (
                "the variant changed nothing: no commit or file differs from the trial's start",
                "什么都没改",
            ),
            (
                "the verifier ended without a verdict: API Error: 529",
                "验收没给出结论：API Error: 529",
            ),
            ("the verifier ended without a verdict", "验收没给出结论"),
            (
                "the worktree changed while it was judged; the verdict was thrown away; what was undone is on branch captain/t_1-saved-1",
                "验收时文件被改动过，这次结论作废；撤掉的改动在分支 captain/t_1-saved-1",
            ),
            (
                "Nothing was checked: git could not read /w/t_1-try-1: fatal: not a git repository",
                "没有验收：git could not read /w/t_1-try-1: fatal: not a git repository",
            ),
            (
                "Nothing was checked: the repository /w/shop was moved away or deleted",
                "没有验收：仓库 /w/shop 被移走或删掉了",
            ),
            (
                "Nothing was checked: /w/t_1-try-1 is on branch fix, not on captain/t_1-try-1",
                "没有验收：任务的文件夹停在分支 `fix` 上，不是任务自己的分支。",
            ),
            ("空列表时少了表头", "空列表时少了表头"),
        ] {
            assert_eq!(in_our_words(daemon), app);
        }
    }
}
