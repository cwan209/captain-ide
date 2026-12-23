//! Why GitHub could not be read, in the person's words, and what they can do about it. The reason
//! is `gh`'s or GitHub's own text, always English.

use crate::{t, tf};

/// `reason` for a line of the strip. One nobody mapped is shown as it is.
#[must_use]
pub fn explain(reason: &str) -> String {
    let low = reason.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    if has(&["saml", "single sign-on"]) {
        return t!(
            "这个组织要求 SSO，gh 的登录还没获得它的授权。在终端运行 gh auth refresh，在浏览器里授权这个组织，再点「刷新状态」。",
            "This organization requires SSO, and gh is not authorized for it. Run gh auth refresh in a terminal, authorize the organization in the browser, then refresh."
        )
        .to_owned();
    }
    if has(&["oauth app access restrictions"]) {
        return t!(
            "这个组织不让 GitHub CLI 读它的仓库，要请管理员批准这个应用。",
            "This organization does not let GitHub CLI read its repositories. Ask an admin to approve the app."
        )
        .to_owned();
    }
    if has(&["ip allow list"]) {
        return t!(
            "这个组织只允许指定的 IP 访问。连上公司的 VPN，再点「刷新状态」。",
            "This organization only allows listed IP addresses. Connect to its VPN, then refresh."
        )
        .to_owned();
    }
    if has(&["gh auth login", "bad credentials", "http 401"]) {
        return t!(
            "gh 没有登录，或者登录过期了。在终端运行 gh auth login，再点「刷新状态」。",
            "gh is not signed in, or its sign-in expired. Run gh auth login in a terminal, then refresh."
        )
        .to_owned();
    }
    if has(&["no such file", "enoent"]) {
        return t!(
            "Captain 找不到 gh 命令。装好 GitHub CLI（brew install gh），再重启 Captain。",
            "Captain cannot find the gh command. Install GitHub CLI (brew install gh), then restart Captain."
        )
        .to_owned();
    }
    if has(&["rate limit"]) {
        return t!(
            "GitHub 暂时限制了读取次数，过一会儿会自动再读。",
            "GitHub is limiting reads for now. Captain tries again by itself."
        )
        .to_owned();
    }
    if has(&["could not resolve to a"]) {
        return match signed_in_as(reason) {
            Some(who) => tf!(
                "gh 登录的是 {who}，这个账号看不到这个仓库或 PR。用 gh auth switch 换一个看得到的账号，再点「刷新状态」。",
                "gh is signed in as {who}, who cannot see this repository or PR. Change accounts with gh auth switch, then refresh."
            ),
            None => t!(
                "gh 登录的账号看不到这个仓库或 PR。用 gh auth switch 换一个看得到的账号，再点「刷新状态」。",
                "The account gh is signed in with cannot see this repository or PR. Change accounts with gh auth switch, then refresh."
            )
            .to_owned(),
        };
    }
    if has(&[
        "error connecting to",
        "timed out",
        "dial tcp",
        "could not resolve host",
    ]) {
        return t!(
            "连不上 GitHub。检查网络或代理，再点「刷新状态」。",
            "GitHub cannot be reached. Check the network or proxy, then refresh."
        )
        .to_owned();
    }
    let line = reason.lines().next().unwrap_or_default();
    tf!("GitHub 没读到：{line}", "GitHub could not be read: {line}")
}

/// `luke` out of the daemon's `… (gh is signed in as luke)`.
fn signed_in_as(reason: &str) -> Option<&str> {
    let (_, rest) = reason.rsplit_once("(gh is signed in as ")?;
    rest.split_once(')').map(|(who, _)| who)
}
