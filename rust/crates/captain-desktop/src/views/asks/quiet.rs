//! What a card says at a glance (Luke 12/22: the cards were too noisy). A permission is one short
//! sentence and a short form of its command; a failure is what went wrong without git's own words.
//! Whatever is left out is one click away, and a command never loses its end unseen: what stands
//! there says that there is more.

use std::borrow::Cow;

use super::card::{ANSWER_IN_TERMINAL, Card, Kind, OUTSIDE_SANDBOX, STOPPED};
use super::daemon_text::KEEPS_TRYING;
use crate::store::model::{Ask, Data};
use crate::{t, tf};

/// A sentence wider than this ends at its first clause.
const SAYS: usize = 72;
/// The most a command takes on the card, in Latin letters: two lines of the tray.
const COMMAND: usize = 72;
/// Of a longer one, this much of its end shows: what a command ends in can matter most.
const END: usize = 24;
/// The most a folder's name takes in a shortened path.
const FOLDER: usize = 12;

/// A permission's text, taken apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wish {
    /// What it is for, in one short sentence.
    pub says: String,
    /// The command or change, short enough for the card. Empty when `says` is all there is.
    pub command: String,
    /// All of it as written, when the card shows less.
    pub whole: String,
    /// It runs outside the sandbox. That says nothing about what it does: the line used to warn of
    /// changes under a command that only read (Luke 12/24).
    pub outside: bool,
}

/// Leaves of a long card what a glance needs; the rest goes in `details`. `daemons`: the text is
/// the daemon's, not an agent's.
#[must_use]
pub fn shorten(
    a: &Ask,
    kind: Kind,
    daemons: bool,
    mut shown: Vec<String>,
    details: &mut String,
) -> (Vec<String>, Wish) {
    let text = match kind {
        Kind::Permission if shown.is_empty() => Some(a.body.as_str()),
        Kind::TerminalPermission => in_terminal(&a.body).0,
        _ => None,
    };
    if let Some(text) = text {
        let mut wish = wish(text);
        shown.push(std::mem::take(&mut wish.says));
        *details = std::mem::take(&mut wish.whole);
        return (shown, wish);
    }
    // An agent's question that quotes an error is all its own: what it asks came after that.
    if daemons
        && details.is_empty()
        && let [only] = shown.as_mut_slice()
        && let Some((lead, words)) = failure(only)
    {
        *only = lead;
        *details = words;
    }
    if captain_protocol::renamed(&a.body).ends_with(KEEPS_TRYING)
        && let Some(last) = shown.last_mut()
    {
        // One card for every task that waits for the sign-in.
        *last += if a.body.contains(SIGN_IN) {
            t!(
                "登录后，Quoll 会自动交付所有做完的任务，这张卡片也会自己关掉。",
                " Once you are signed in, Quoll delivers every finished task by itself, and this card closes."
            )
        } else {
            t!(
                "Quoll 会继续自动重试，推上去后这张卡片会自己关掉。",
                " Quoll keeps trying by itself, and this card closes once the code is out."
            )
        };
    }
    (shown, Wish::default())
}

/// What a closed card asks, on a line of its own: of two of Captain's questions the second said
/// only who asks (exploratory 12/23). `None` where the heading already says it all.
#[must_use]
pub fn gist(c: &Card) -> Option<String> {
    let first = || c.body.iter().flat_map(|b| b.lines());
    let line = match c.kind {
        // What a permission runs is never read as Markdown. Its reason for the terminal is first.
        Kind::Permission => return said(first().next()?),
        Kind::TerminalPermission => return said(first().last()?),
        Kind::Question
        | Kind::TerminalQuestion
        | Kind::VerifyFail
        | Kind::Blocked
        | Kind::Handover => match &c.asked {
            Some(q) => q.question.clone(),
            None => first().find(|l| !l.trim().is_empty())?.to_owned(),
        },
        // "CI passed" three times over left open which pull request (Mac mini 12/23).
        Kind::Note => return said(first().next().filter(|l| l.starts_with("PR #"))?),
        _ => return None,
    };
    let line = plain(&line);
    let line = line.trim_start_matches(['-', '>', ' ']);
    // A heading's mark, not the one of a PR's number.
    let words = line.trim_start_matches('#');
    let line = if words.starts_with(' ') {
        words.trim_start()
    } else {
        line
    };
    // "Post this in your name?" alone said nothing of the words (real Claude, 12/25).
    let quoted = c.asked.iter().flat_map(|q| q.quoted.lines());
    let words = quoted
        .filter_map(|l| l.trim_start().strip_prefix('>'))
        .map(plain)
        .find(|l| !l.trim().is_empty());
    if let Some(words) = words {
        let pr = c.asked.as_ref().and_then(|q| {
            let own = |t: &str| {
                let lines = t.lines().filter(|l| !l.trim_start().starts_with('>'));
                lines.map(plain).collect::<Vec<_>>().join("\n")
            };
            let around = [&q.context, &q.quoted, &q.notes].map(|t| own(t)).join("\n");
            let n = the_pr(&around).filter(|_| the_pr(line).is_none())?;
            Some(format!("#{n} · "))
        });
        let pr = pr.unwrap_or_default();
        return said(&format!("{pr}{line} {words}"));
    }
    // "Comment on #3:" left out the comment the person says yes to (real Claude, 12/25).
    if line.trim_end().ends_with([':', '：']) {
        let told = c
            .asked
            .as_ref()
            .map(|q| q.notes.lines().collect::<Vec<_>>());
        let told = told.unwrap_or_else(|| {
            first()
                .skip_while(|l| l.trim().is_empty())
                .skip(1)
                .collect()
        });
        let mut next = told
            .into_iter()
            .map(|l| plain(l.trim_start_matches(['>', '-', '#', ' '])));
        if let Some(next) = next.find(|l| !l.trim().is_empty()) {
            return said(&format!("{line} {next}"));
        }
    }
    // "它是不是要先连 VPN？" with "it" named only in the open card (real Claude, 12/25).
    let context = c.asked.as_ref().filter(|_| refers_back(line));
    if let Some(before) = context.and_then(|q| last_sentence(&q.context)) {
        return said(&format!("{} {line}", plain(before)));
    }
    said(line)
}

/// The number of the first PR that `text` names as `#3`.
fn the_pr(text: &str) -> Option<&str> {
    text.split('#').skip(1).find_map(|after| {
        let end = after.find(|c: char| !c.is_ascii_digit());
        Some(&after[..end.unwrap_or(after.len())]).filter(|n| !n.is_empty())
    })
}

/// Whether a question begins with a word for something that was named before it.
fn refers_back(question: &str) -> bool {
    const ASKS: [&str; 13] = [
        "is", "are", "was", "were", "do", "does", "did", "has", "have", "can", "could", "should",
        "will",
    ];
    let lower = question.to_lowercase();
    let mut words = lower.split_whitespace().peekable();
    words.next_if(|w| ASKS.contains(w));
    let named = words.next().is_some_and(|w| matches!(w, "it" | "they"));
    named || question.starts_with(['它', '他', '她'])
}

fn last_sentence(text: &str) -> Option<&str> {
    const ENDS: [&str; 7] = ["。", "！", "？", "\n", ". ", "! ", "? "]; // lang: as-is
    let text = text.trim();
    let body = text.trim_end_matches(['。', '！', '？', '.', '!', '?']);
    let from = ENDS.iter().filter_map(|e| Some(body.rfind(e)? + e.len()));
    text.get(from.max().unwrap_or(0)..)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Without Markdown marks, a link by its text: for the line of a closed card, and for a quote above
/// the input box of the chat.
#[must_use]
pub fn plain(quote: &str) -> String {
    let mut rest = quote.strip_prefix("> ").unwrap_or(quote);
    let mut out = String::new();
    while let Some((before, link)) = rest.split_once('[') {
        out.push_str(before);
        let whole = link
            .split_once("](")
            .filter(|(text, _)| !text.contains(['[', ']']))
            .and_then(|(text, to)| to.split_once(')').map(|(_, after)| (text, after)));
        if let Some((text, after)) = whole {
            out.push_str(text);
            rest = after;
        } else {
            out.push('[');
            rest = link;
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

fn said(line: &str) -> Option<String> {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// The ask without the `[trial tr_…]` the daemon puts before what a version of an eval asks:
/// [`version`] says it in the person's words.
#[must_use]
pub fn without_trial(a: &Ask) -> Cow<'_, Ask> {
    let rest = a
        .body
        .strip_prefix("[trial ")
        .and_then(|b| b.split_once("] "));
    rest.map_or(Cow::Borrowed(a), |(_, body)| {
        Cow::Owned(Ask {
            body: body.to_owned(),
            ..a.clone()
        })
    })
}

/// Which version of an eval asks, numbered as on the eval page.
#[must_use]
pub fn version(d: &Data, a: &Ask) -> Option<String> {
    let run = d.runs.get(a.run_id.as_ref()?)?;
    Some(format!("#{} {}", run.variant?, run.model))
}

/// Takes the text of a permission apart: `[mark]what it is for`, a blank line, what runs.
#[must_use]
pub fn wish(body: &str) -> Wish {
    let marked = body.strip_prefix(OUTSIDE_SANDBOX);
    let outside = marked.is_some();
    // Nothing to say about the other mark: the card's heading asks for the yes already.
    let body = marked.or(body.strip_prefix(STOPPED)).unwrap_or(body);
    let (first, runs) = body.split_once("\n\n").unwrap_or((body, ""));
    let (first, runs) = (first.trim(), runs.trim_end());
    let says = if first == "Bash" {
        t!("要运行一条命令", "Wants to run a command").to_owned()
    } else if runs.is_empty() {
        // All there is to go by: it stays as written.
        first.to_owned()
    } else {
        clause(&short_paths(first))
    };
    let command = short(runs);
    let left_out = command != runs || (says != first && first != "Bash");
    let whole = match (left_out, first == "Bash" || says == first) {
        (false, _) => String::new(),
        (true, true) => runs.to_owned(),
        (true, false) => format!("{first}\n\n{runs}"),
    };
    Wish {
        says,
        command,
        whole,
        outside,
    }
}

/// `text` of a permission the terminal answers: the wish, and the daemon's line on why.
#[must_use]
pub fn in_terminal(body: &str) -> (Option<&str>, &str) {
    match body.rfind("\n\n") {
        Some(cut) if body.ends_with(ANSWER_IN_TERMINAL) => (Some(&body[..cut]), &body[cut + 2..]),
        _ => (None, body),
    }
}

/// How what git, ssh, gh and GitHub say begins, where the daemon quotes it.
const QUOTED: [&str; 9] = [
    "fatal: ",
    "error: ",
    "remote: ",
    "ssh: ",
    "To ",
    "HTTP ",
    "error connecting to ",
    "GitHub did not say which PRs there are: ",
    "could not fetch ",
];

/// How they say that they did not get through, in lower case (`git/ship/offline.rs`).
const OFFLINE: [&str; 11] = [
    "could not resolve host",
    "failed to connect to",
    "couldn't connect to server",
    "error connecting to",
    "connection refused",
    "connection reset",
    "connection timed out",
    "operation timed out",
    "network is unreachable",
    "network is down",
    "no route to host",
];

/// gh names it in each of its refusals.
const SIGN_IN: &str = "gh auth login";

/// The most common reasons, in the person's words.
fn plainly(words: &str) -> Option<&'static str> {
    let low = words.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|w| low.contains(w));
    if has(&[SIGN_IN]) {
        Some(t!(
            "gh 没有登录 GitHub，在终端里运行 gh auth login",
            "gh is not signed in to GitHub; run gh auth login in a terminal"
        ))
    } else if has(&["(fetch first)", "(non-fast-forward)"]) {
        Some(t!(
            "这个分支在远程有别的提交",
            "the branch has other commits on the remote"
        ))
    } else if has(&["rate limit exceeded", "secondary rate limit"]) {
        Some(t!(
            "对 GitHub 的请求太多，它暂时不回答",
            "too many requests to GitHub, so it does not answer for a while"
        ))
    } else if has(&["http 500", "http 502", "http 503", "http 504"]) {
        Some(t!("GitHub 出了故障", "GitHub has a problem"))
    } else if has(&OFFLINE) {
        Some(t!("连不上网络", "no connection"))
    } else {
        None
    }
}

/// A failure said by the daemon, and git's own words for it when it quotes them. Those end with
/// their line: what to do about it is on the next one, and stays.
#[must_use]
pub fn failure(text: &str) -> Option<(String, String)> {
    let at = (QUOTED.iter())
        .flat_map(|q| [format!("：{q}"), format!(": {q}")]) // lang: as-is
        .filter_map(|m| text.find(&m))
        .min()?;
    let (lead, rest) = text.split_at(at);
    let rest = rest.trim_start_matches(['：', ':', ' ']);
    let (words, after) = rest.find('\n').map_or((rest, ""), |end| rest.split_at(end));
    let lead = match plainly(words) {
        Some(why) => tf!("{lead}：{why}。{after}", "{lead}: {why}.{after}"),
        None => tf!("{lead}。{after}", "{lead}.{after}"),
    };
    Some((lead, words.to_owned()))
}

/// The first clause of a sentence too long for a glance.
fn clause(s: &str) -> String {
    const ENDS: [&str; 6] = [" (", "（", "; ", "；", ". ", "。"]; // lang: as-is
    if columns(s) <= SAYS {
        return s.to_owned();
    }
    let end = ENDS
        .iter()
        .filter_map(|m| s.find(m))
        .filter(|at| columns(&s[..*at]) >= SAYS / 5)
        .min();
    end.map_or_else(|| s.to_owned(), |at| s[..at].to_owned())
}

/// The command on two lines at most: folders shortened, and of a long one its start and its end.
fn short(runs: &str) -> String {
    let mut lines = runs.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        return String::new();
    };
    let more = lines.count();
    let line = clip(&short_paths(first));
    if more == 0 {
        line
    } else {
        tf!("{line}\n… 还有 {more} 行", "{line}\n… {more} more lines")
    }
}

fn clip(line: &str) -> String {
    if columns(line) <= COMMAND {
        return line.to_owned();
    }
    let head = take(line.chars(), COMMAND - END);
    let end: String = take(line.chars().rev(), END).chars().rev().collect();
    // From a whole word on, when it has one.
    let end = end.split_once(' ').map_or(end.as_str(), |(_, words)| words);
    format!("{head} … {end}")
}

fn take(chars: impl Iterator<Item = char>, width: usize) -> String {
    let mut used = 0;
    chars
        .take_while(|c| {
            used += if c.is_ascii() { 1 } else { 2 };
            used <= width
        })
        .collect()
}

/// `/Users/me/repos/shop/src/main.rs` as `…/src/main.rs`. An address stays whole.
fn short_paths(line: &str) -> String {
    let ends = |c: char| c.is_whitespace() || "\"'`;|&<>()=,".contains(c);
    let mut out = String::new();
    let mut rest = line;
    while !rest.is_empty() {
        let word = rest.find(ends).unwrap_or(rest.len());
        out.push_str(&short_path(&rest[..word]));
        rest = &rest[word..];
        let gap = rest.find(|c| !ends(c)).unwrap_or(rest.len());
        out.push_str(&rest[..gap]);
        rest = &rest[gap..];
    }
    out
}

fn short_path(word: &str) -> String {
    let whole = || word.to_owned();
    if !(word.starts_with('/') || word.starts_with("~/")) {
        return whole();
    }
    let parts: Vec<&str> = word.split('/').filter(|p| !p.is_empty()).collect();
    let [_, .., folder, name] = parts.as_slice() else {
        return whole();
    };
    let slash = if word.ends_with('/') { "/" } else { "" };
    let folder = if columns(folder) > FOLDER {
        format!("{}…", take(folder.chars(), FOLDER))
    } else {
        (*folder).to_owned()
    };
    format!("…/{folder}/{name}{slash}")
}

/// About how wide `s` is, in Latin letters: a Chinese one takes two.
#[must_use]
pub fn columns(s: &str) -> usize {
    s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::asks::card::card;

    #[test]
    fn a_closed_card_says_what_it_asks() {
        let gist = |kind: &str, body: &str| {
            let a = Ask {
                kind: kind.into(),
                body: body.into(),
                ..Ask::default()
            };
            gist(&card(&Data::default(), &a))
        };
        // The question, not what stands before it; its marks are not drawn there.
        let asks = "两个价目表不一样。用**哪一份**？\nA. 新的\nB. 旧的";
        assert_eq!(gist("question", asks).as_deref(), Some("用哪一份？"));
        let told = "\n## 数据库  没有\n细节";
        assert_eq!(gist("question", told).as_deref(), Some("数据库 没有"));
        // A link by its text, and what is to be posted (real Claude, 12/25).
        let url = "https://github.com/acme/site/pull/3";
        let post = format!("在 [#3 批准或拒绝]({url}) 上发这条评论，可以吗？\n\n> 已改。");
        let line = "在 #3 批准或拒绝 上发这条评论，可以吗？ 已改。";
        assert_eq!(gist("question", &post).as_deref(), Some(line));
        let post = format!(
            "用你的名字在 GitHub 上发表这段话？位置：[#3]({url})\n\n> \n> Thanks, **done**.\n> More"
        );
        let line = "#3 · 用你的名字在 GitHub 上发表这段话？ Thanks, done.";
        assert_eq!(gist("question", &post).as_deref(), Some(line));
        // Which PR stands above the question, too.
        let post =
            format!("Mira 在 [#2 加一列]({url}) 里问了一句。\n要这样回吗？\n\n> Yes, it stays.");
        let line = "#2 · 要这样回吗？ Yes, it stays.";
        assert_eq!(gist("question", &post).as_deref(), Some(line));
        let post = format!("评论到 [#3]({url})：\n\n> 已改，**谢谢**。\n> 第二行");
        let line = "评论到 #3： 已改，谢谢。";
        assert_eq!(gist("question", &post).as_deref(), Some(line));
        assert_eq!(gist("question", "选一个：").as_deref(), Some("选一个："));
        assert_eq!(gist("question", "#3 合吗？").as_deref(), Some("#3 合吗？"));
        // What "it" is.
        let vpn = "又试了 3 次。还是找不到 sms.example.test：查不到这个域名。它是不是要先连 VPN？知道 IP 的话写在回答里。";
        let line = "还是找不到 sms.example.test：查不到这个域名。 它是不是要先连 VPN？";
        assert_eq!(gist("question", vpn).as_deref(), Some(line));
        let en = "Tried again. The host sms.example.test is not found. Does it need the VPN?";
        let line = "The host sms.example.test is not found. Does it need the VPN?";
        assert_eq!(gist("question", en).as_deref(), Some(line));
        // A command keeps its own marks.
        let runs = "Deletes `*` in **build**";
        assert_eq!(gist("permission", runs).as_deref(), Some(runs));
        assert_eq!(gist("plan_review", "Plan is ready"), None);
        let news = "PR acme/app#12: CI passed on 1a2b3c4\nhttps://github.com/acme/app/pull/12";
        assert_eq!(gist("event", news).as_deref(), Some("PR #12 的 CI 过了。"));
    }

    #[test]
    fn a_permission_is_a_sentence_and_a_short_command_with_all_of_it_kept() {
        let body = "⚠ OUTSIDE SANDBOX · Copies the new price list over the old one (the old one is kept beside it as prices.old.csv)\n\ncp /Users/me/work/shop/new-price-list-for-spring/prices.csv /Users/me/work/shop/data/prices.csv";
        let w = wish(body);
        assert!(w.outside);
        assert_eq!(w.says, "Copies the new price list over the old one");
        assert_eq!(w.command, "cp …/new-price-li…/prices.csv …/data/prices.csv");
        // Nothing is lost: the sentence and the command stand whole behind the click.
        assert!(w.whole.contains("(the old one is kept"), "{}", w.whole);
        assert!(w.whole.ends_with("/shop/data/prices.csv"), "{}", w.whole);
    }

    #[test]
    fn a_short_command_is_whole_and_has_nothing_to_unfold() {
        let w = wish("Clear the cache\n\nuv cache clean");
        assert_eq!(
            (w.says.as_str(), w.command.as_str()),
            ("Clear the cache", "uv cache clean")
        );
        assert_eq!((w.whole.as_str(), w.outside), ("", false));
        let w = wish("Bash\n\nrm -rf y");
        assert_eq!(
            (w.says.as_str(), w.command.as_str()),
            ("要运行一条命令", "rm -rf y")
        );
        assert_eq!(w.whole, "");
        // No command of its own: the line is all there is.
        assert_eq!(
            wish("WebFetch: https://a.b/c/d/e").says,
            "WebFetch: https://a.b/c/d/e"
        );
    }

    #[test]
    fn a_long_command_shows_its_end_and_says_there_is_more() {
        let long = format!("echo {} && rm -rf /srv", "x".repeat(200));
        let w = wish(&format!("Bash\n\n{long}"));
        assert!(w.command.ends_with("&& rm -rf /srv"), "{}", w.command);
        assert!(w.command.contains(" … "), "{}", w.command);
        assert_eq!(w.whole, long);
        let w = wish("Bash\n\ncd x &&\nrm -rf y\n");
        assert_eq!(w.command, "cd x &&\n… 还有 1 行");
        assert_eq!(w.whole, "cd x &&\nrm -rf y");
    }

    #[test]
    fn a_failure_keeps_gits_words_for_the_click() {
        let (lead, words) = failure("任务做完了，但代码没能推到 GitHub：fatal: unable to access 'https://a.b/c.git/': Could not resolve host: a.b。").unwrap_or_default();
        assert_eq!(lead, "任务做完了，但代码没能推到 GitHub：连不上网络。");
        assert!(words.starts_with("fatal: unable"), "{words}");
        assert_eq!(failure("用哪个数据库？"), None);
    }

    #[test]
    fn what_to_do_about_a_failure_stays_and_common_ones_have_words() {
        for (said, plain) in [
            (
                "ssh: connect to host github.com port 22: Operation timed out fatal: Could not read from remote repository",
                "：连不上网络",
            ),
            (
                "error connecting to api.github.com; check your internet connection",
                "：连不上网络",
            ),
            (
                "To get started with GitHub CLI, please run:  gh auth login",
                "：gh 没有登录 GitHub，在终端里运行 gh auth login",
            ),
            (
                "GitHub did not say which PRs there are: HTTP 502: Bad Gateway",
                "：GitHub 出了故障",
            ),
            (
                "To github.com:acme/app.git ! [rejected] x -> x (fetch first) error: failed",
                "：这个分支在远程有别的提交",
            ),
            ("remote: GH006: Protected branch update failed", ""),
        ] {
            let (lead, words) =
                failure(&format!("没改成：{said}。\n到 GitHub 上改。")).unwrap_or_default();
            assert_eq!(lead, format!("没改成{plain}。\n到 GitHub 上改。"));
            assert_eq!(words, format!("{said}。"));
        }
    }
}
