//! Whether the person's own words ask for one thing on one PR (Luke 12/24: approving a PR took a
//! whole task). Captain reads the conversation; this is the check that does not trust it, since a
//! ticket or a PR comment can talk Captain into something. It says no when in doubt: Captain then
//! asks on a card, and a wrong no costs one click, a wrong yes a merge. So it knows what an order
//! looks like, not what spoils one: a word it does not know ("tomorrow", "谁") makes it no order.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use given::is_given_to;
use several::{HowMany, answered, is_among, is_held, is_list, is_of_the_rest, several};

mod given;
mod several;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Approve,
    Merge,
    Close,
    Comment,
    Label,
}

/// What the person said, and what the chat said before it, newest last.
#[derive(Debug, Default)]
pub struct Said<'a> {
    pub words: &'a str,
    pub before: Vec<&'a str>,
    /// Of those, the person's own messages.
    pub mine: Vec<&'a str>,
    /// The open PRs of the repository of the PR in question, where GitHub was asked.
    pub open: BTreeSet<String>,
    /// The PRs Quoll opened.
    pub own: BTreeSet<String>,
}

/// The patterns are constants, checked by the tests; one that did not compile would match nothing.
fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"https://([\w.-]+/[\w.-]+/[\w.-]+)/pull/(\d+)"));
static NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)(?:([\w.-]+/[\w.-]+)#|#|\b(?:pr|pull request)\s*#?)(\d+)\b"));
static BARE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"\d+"));
/// What an order may say besides its verb and the PR. Whatever is left over makes it no order.
static FILLER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:(?:can|could) you|you can|go ahead(?: and)?|for me|thank you|(?:the |this |that )?(?:prs?|pull requests?)|",
        r"please|pls|thanks|thx|ok|okay|yes|yep|as is|only|just|now|again|it|this|that|them|both|and)\b|",
        r"帮我|帮忙|给我|麻烦|谢谢|好的|这个|那个|那就|一下|现在|马上|直接|[请你把将给它这那吧和只都]|👍",
    ))
});
/// What a sentence of its own may say about the PR beside the order.
static PRAISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:(?:it )?(?:looks|is|are|all) (?:good|great|fine|ok|okay|ready)(?: to me)?|",
        r"no (?:problems?|issues?|bugs?|comments?)|not bad|good|great|nice|perfect)\b|",
        r"没有?问题|没毛病|不错|看起来|很好|好的|我?(?:都|已经)?看过了|[好行]",
    ))
});
/// The words around a comment or a label.
static AROUND_TEXT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r#"(?i)\b(?:on|to|as|with|in|under|that|saying|a|the|add|leave|put|review)\b|一[个条句]|[在上下里加打个条说为]|["'`“”‘’「」]"#,
    )
});
/// An approval may hold up the merge in the same breath, of the PR it is for.
static NO_MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:\b(?:but )?(?:don['’]?t|do not) (?:merge|close)(?: it)?(?: yet)?|(?:但是?)?先?(?:别|不要?)(?:合并|关闭?))\s*(?:$|[,，.。;；!！\n])",
    )
});
static POLITE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?i)\b(?:can|could) you\b"));
/// Where an English word meets a Chinese one: `\b` sees no border there.
static BORDER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"([\x21-\x7e])(\p{Han})|(\p{Han})([\x21-\x7e])"));
/// A number glued to a verb ("41approve", "merge41"). Not any letter: an address has both.
static GLUED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(\d)(approve|lgtm|merge|close|comment|reply|label|tag)\b|\b(approve|lgtm|merge|close|comment|reply|label|tag)(\d)",
    )
});
/// Takes back or holds up what was said before.
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:don['’]?t|do not|not|never|nvm|no|without|stop|wait|hold|hang on|cancel|undo|revert|scratch|leave|keep|actually|later|instead)\b|",
        r"别|不|没|勿|无需|等|算了|取消|撤|停|先|慢|再想|再看|晚点|回头",
    ))
});
/// Asks for the same once more, after it failed.
static AGAIN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:try (?:it |that )?(?:again|once more)|retry(?: it)?)\b|再试(?:一[次下遍]|试)?|再来一[次遍]|重试(?:一[次下])?",
    )
});

fn all(re: &LazyLock<Option<Regex>>) -> Option<&Regex> {
    re.as_ref()
}

fn matches(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    // A pattern that is missing must not let anything through: it "matches" what forbids.
    all(re).is_none_or(|r| r.is_match(text))
}

impl Action {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Merge => "merge",
            Self::Close => "close",
            Self::Comment => "comment",
            Self::Label => "label",
        }
    }

    fn verb(self) -> &'static LazyLock<Option<Regex>> {
        static APPROVE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\b(approve|lgtm)\b|批准|批了|批一下"));
        static MERGE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\bmerge\b|合并|合了|合掉|合吧|合进|合一下"));
        static CLOSE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\bclose\b|关闭|关掉|关了"));
        static COMMENT: LazyLock<Option<Regex>> = LazyLock::new(|| {
            regex(r"(?i)\b(comment|reply|post|say|write)\b|评论|留言|回复|回一句|写")
        });
        static LABEL: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\b(label|tag)\b|标签|打标|标上"));
        match self {
            Self::Approve => &APPROVE,
            Self::Merge => &MERGE,
            Self::Close => &CLOSE,
            Self::Comment => &COMMENT,
            Self::Label => &LABEL,
        }
    }

    fn asked_for(self, text: &str) -> bool {
        self.verb().as_ref().is_some_and(|r| r.is_match(text))
    }
}

/// The person's own lines: what they quote is somebody else's.
fn own_lines(text: &str) -> String {
    let own = text.lines().filter(|l| !l.trim_start().starts_with('>'));
    own.collect::<Vec<_>>().join("\n")
}

/// What they quote, `None` when they quote nothing.
fn quoted(text: &str) -> Option<String> {
    let lines = text.lines().filter(|l| l.trim_start().starts_with('>'));
    let quoted = lines.collect::<Vec<_>>().join("\n");
    (!quoted.is_empty()).then_some(quoted)
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where `text` stands in `words`. Captain may begin it with a capital and end it with a full stop,
/// as a sentence on GitHub does (the first real run was refused for that).
fn find_text<'a>(words: &'a str, text: &str) -> Option<&'a str> {
    let text = squeezed(text);
    let text = text.trim_end_matches(['.', '。']);
    let first = text.chars().next()?;
    let rest = text.get(first.len_utf8()..)?;
    let found = |start: String| {
        let at = words.find(&format!("{start}{rest}"))?;
        words.get(at..at + start.len() + rest.len())
    };
    found(first.to_string()).or_else(|| found(first.to_lowercase().to_string()))
}

/// Every PR address in `text`.
fn urls(text: &str) -> BTreeSet<String> {
    let found = all(&URL).into_iter().flat_map(|r| r.find_iter(text));
    found.map(|m| m.as_str().to_owned()).collect()
}

/// `url` itself when it is the address of a PR and nothing more.
#[must_use]
pub fn is_pr(url: &str) -> bool {
    all(&URL)
        .and_then(|r| r.find(url))
        .is_some_and(|m| m.as_str() == url)
}

fn replaced(re: &LazyLock<Option<Regex>>, text: &str, with: &str) -> String {
    all(re).map_or_else(
        || text.to_owned(),
        |r| r.replace_all(text, with).into_owned(),
    )
}

fn without(re: &LazyLock<Option<Regex>>, text: &str) -> String {
    replaced(re, text, " ")
}

/// `text` with a space wherever English and Chinese, or a number and a verb, touch.
fn spaced(text: &str) -> String {
    let once = |t: &str| {
        all(&BORDER).map_or_else(
            || t.to_owned(),
            |r| r.replace_all(t, "$1$3 $2$4").into_owned(),
        )
    };
    // A single letter between two characters is one border at a time.
    replaced(&GLUED, &once(&once(text)), "$1$3 $2$4")
}

/// "41 合并了" reports that it is merged. "合了吧", "直接合了" and "把 41 合了" ask for it, and so does a
/// bare "合了", which names nothing it could report on. `clause` has `#` where it names a PR.
fn reports(clause: &str) -> bool {
    let has = |words: &[&str]| words.iter().any(|w| clause.contains(w));
    if !has(&["了", "啦"]) || clause.contains('吧') {
        return false;
    }
    has(&["你"]) || (has(&["#", "它", "这个", "那个"]) && !has(&["把", "帮", "请", "麻烦", "直接"]))
}

const ACTIONS: [Action; 5] = [
    Action::Approve,
    Action::Merge,
    Action::Close,
    Action::Comment,
    Action::Label,
];

/// Whether `words` hold nothing but orders and what goes with them. `action` is the one looked for.
fn is_plain(words: &str, action: Action) -> bool {
    let mut words = spaced(words);
    for pr in [&URL, &NUMBER, &BARE] {
        words = replaced(pr, &words, " # ");
    }
    let final_act = matches!(action, Action::Merge | Action::Close);
    if words.contains("..") || (final_act && words.contains(['?', '？'])) {
        return false;
    }
    let has_text = matches!(action, Action::Comment | Action::Label);
    let words = if action == Action::Approve {
        without(&NO_MERGE, &words)
    } else {
        words
    };
    words
        .split([',', '，', '.', '。', ';', '；', ':', '：', '!', '！', '\n'])
        .all(|clause| {
            let orders = ACTIONS
                .iter()
                .filter(|a| has_text || !matches!(a, Action::Comment | Action::Label))
                .filter(|a| a.asked_for(clause));
            let mut left = clause.to_owned();
            let mut order = false;
            for a in orders {
                order = true;
                left = without(a.verb(), &left);
            }
            if order && reports(clause) {
                return false;
            }
            if order {
                left = left.replace(['了', '啦'], " ");
            } else {
                left = without(&PRAISE, &left);
            }
            if has_text {
                left = without(&AROUND_TEXT, &left);
            }
            if matches(&POLITE, clause) {
                left = left.replace(['?', '？'], " ");
            }
            let left = without(&FILLER, &left);
            left.chars()
                .all(|c| c.is_whitespace() || "#-、&".contains(c))
        })
}

/// Whether the person takes the order for `action` back or holds it up in `later`, said after it.
/// A merge and a close cannot wait for a word this file knows: anything but a thank-you, "try
/// again" or one more order of the same kind holds them up.
#[must_use]
pub fn takes_back(later: &str, action: Action) -> bool {
    let own = own_lines(later);
    if matches!(action, Action::Merge | Action::Close) {
        let other = ACTIONS
            .iter()
            .any(|a| *a != action && a.asked_for(&spaced(&own)));
        return other || !is_plain(&without(&AGAIN, &own), action);
    }
    matches(&NOT, &without(&PRAISE, &own))
}

/// `words` without the name of `url`'s repository where it says which PR is meant ("the site PR",
/// "site #41", "site 那个 PR", "site 那三个"), and whether it was there. Nowhere else: a repository can have the
/// name of any word.
fn without_repo(words: &str, url: &str) -> (String, bool) {
    let words = spaced(words);
    let mut parts = url.rsplit('/').skip(2);
    let (Some(name), Some(owner)) = (parts.next(), parts.next()) else {
        return (words, false);
    };
    let (name, owner) = (regex::escape(name), regex::escape(owner));
    let pattern = format!(
        r"(?i)(^|[^\w./-])(?:{owner}/)?{name}\s*(?:'s|’s|的|那个|这个)?\s*(#\s*\d|(?:prs?|pull requests?)\b|[那这]?\s*[两俩二三四五六2-9]\s*个|[那这]?俩)"
    );
    let Some(re) = regex(&pattern) else {
        return (words, false);
    };
    let named = re.is_match(&words);
    (re.replace_all(&words, "$1$2").into_owned(), named)
}

/// Why `said` is no order to do `action` on the PR at `url`; `None` when it plainly is one.
/// `text` is the comment or the label.
#[must_use]
pub fn refusal(said: &Said<'_>, action: Action, url: &str, text: Option<&str>) -> Option<String> {
    let mut words = own_lines(said.words);
    if let Some(text) = text {
        // It is theirs only word for word, and what it says is no order of its own.
        let all_words = squeezed(&words);
        let Some(given) = find_text(&all_words, text) else {
            return Some("the person did not write this text, word for word".to_owned());
        };
        words = all_words.replacen(given, " ", 1);
    }
    let (words, repo_named) = without_repo(&words, url);
    let (words, how_many) = match several(&spaced(&words)) {
        Some((words, how)) if text.is_none() => (words, Some(how)),
        _ => (words, None),
    };
    if !action.asked_for(&spaced(&words)) {
        return Some("the person's words do not ask for this".to_owned());
    }
    if !is_plain(&words, action) {
        return Some("the person's words say more than a plain order to do this now".to_owned());
    }
    which(said, &words, (repo_named, how_many), action, url)
}

const UNCLEAR: &str = "their answer to the card does not plainly say so";

/// Why the person's `answer` to the card `question` is no order to do `action` on the PR at `url`.
#[must_use]
pub fn card_refusal(
    question: &str,
    answer: &str,
    action: Action,
    url: &str,
    text: Option<&str>,
) -> Option<String> {
    let of_it = is_card_of(question, url)
        || (text.is_none() && is_named(question, url) && is_list(question, action));
    if !of_it {
        return Some(
            "the card they answered names other PRs, and does not say how many it is for"
                .to_owned(),
        );
    }
    if text.is_some_and(|t| find_text(&squeezed(question), t).is_none()) {
        return Some("the card they answered does not show this text".to_owned());
    }
    let Some(answer) = answered(question, answer) else {
        return Some(UNCLEAR.to_owned());
    };
    let number = url.rsplit('/').next().unwrap_or_default();
    let other = all(&BARE).is_none_or(|r| r.find_iter(&answer).any(|m| m.as_str() != number));
    let plain = action.asked_for(&answer) && is_plain(&answer, action);
    (other || !plain || !is_given_to(&answer, action, url)).then(|| UNCLEAR.to_owned())
}

/// Whether the card `question` is about the PR at `url` and no other.
#[must_use]
pub fn is_card_of(question: &str, url: &str) -> bool {
    urls(question) == BTreeSet::from([url.to_owned()])
}

/// Whether the card `question` names the PR at `url`, alone or among others.
#[must_use]
pub fn is_named(question: &str, url: &str) -> bool {
    urls(question).contains(url)
}

/// How `own` names PRs without a URL: `#41`, `PR 41`, `acme/site#41`, or a bare `41` when that is
/// the number of a PR in the chat; failing that, any number.
fn numbers(own: &str, in_chat: &BTreeSet<String>) -> Vec<(Option<String>, String)> {
    let named: Vec<_> = all(&NUMBER)
        .into_iter()
        .flat_map(|r| r.captures_iter(own))
        .map(|c| (c.get(1).map(|m| m.as_str().to_owned()), c[2].to_owned()))
        .collect();
    if !named.is_empty() {
        return named;
    }
    let bare: Vec<String> = all(&BARE)
        .into_iter()
        .flat_map(|r| r.find_iter(own))
        .map(|m| m.as_str().to_owned())
        .collect();
    let of_pr = |n: &&String| in_chat.iter().any(|u| u.ends_with(&format!("/{n}")));
    let known: Vec<String> = bare.iter().filter(of_pr).cloned().collect();
    let found = if known.is_empty() { bare } else { known };
    found.into_iter().map(|n| (None, n)).collect()
}

/// Why it is not clear that `own`, the words of `said` without quotes and the text, is about the PR
/// at `url`. `repo_named`: they named its repository, so the PRs of others are not in question.
/// `how_many`: the order is for several.
fn which(
    said: &Said<'_>,
    own: &str,
    (repo_named, how_many): (bool, Option<HowMany>),
    action: Action,
    url: &str,
) -> Option<String> {
    const OTHER: &str = "the person named another PR";
    let (repo, number) = all(&URL)
        .and_then(|r| r.captures(url))
        .map(|c| (c[1].to_owned(), c[2].to_owned()))?;
    let mut own = spaced(own);
    if action == Action::Approve {
        own = without(&NO_MERGE, &own);
    }
    let mixed_up = || {
        (!is_given_to(&own, action, url)).then(|| {
            "they name several PRs or orders, and not plainly this one for this".to_owned()
        })
    };
    let named = urls(&own);
    if !named.is_empty() {
        if !named.contains(url) {
            return Some(OTHER.to_owned());
        }
        return mixed_up();
    }
    let in_question = |t: &str| {
        let mut prs = urls(t);
        prs.retain(|u| !repo_named || u.starts_with(&format!("https://{repo}/pull/")));
        prs
    };
    let none = BTreeSet::new();
    // What is open there says which PR is meant only when they named the repository.
    let open = if repo_named { &said.open } else { &none };
    if how_many.is_some_and(|how| is_held(how, said, url)) {
        return Some("the person held this PR up before".to_owned());
    }
    if let Some(HowMany::Rest(count)) = how_many {
        let named = said.before.iter().flat_map(|t| in_question(t)).collect();
        let these = quoted(said.words).is_none() && is_of_the_rest(count, &named, said, url);
        return (!these).then(|| {
            "it is not clear which PRs are left: not every open one named in the chat is Quoll's own, or this is not one of them, or their number differs".to_owned()
        });
    }
    if let Some(how) = how_many {
        let quoted = quoted(said.words);
        let chat: Vec<&str> = quoted
            .as_deref()
            .map_or_else(|| said.before.iter().rev().copied().collect(), |q| vec![q]);
        let chat = chat.into_iter().map(in_question);
        return (!is_among(how, chat, open, url)).then(|| {
            "it is not clear which PRs the person means: those named last in the chat are not as many, or not this one".to_owned()
        });
    }
    let in_chat: BTreeSet<String> = said.before.iter().flat_map(|t| in_question(t)).collect();
    let numbers = numbers(&own, &in_chat);
    let this = |(r, n): &(Option<String>, String)| {
        *n == number && r.as_ref().is_none_or(|r| repo.ends_with(&format!("/{r}")))
    };
    if numbers.iter().any(this) {
        let mut same = in_chat
            .iter()
            .filter(|u| u.ends_with(&format!("/{number}")));
        if same.clone().any(|u| u != url) {
            return Some("the chat has several PRs with this number".to_owned());
        }
        let known = same.next().is_some() || open.contains(url);
        if !known && action == Action::Merge {
            return Some("the chat does not show which repository's PR this is".to_owned());
        }
        return mixed_up();
    }
    if !numbers.is_empty() {
        return Some(OTHER.to_owned());
    }
    // "approve it": the PR in what they quote, else the one spoken of last, when it is one alone.
    let last = quoted(said.words).map_or_else(
        || {
            let mut chat = said.before.iter().rev().map(|t| in_question(t));
            chat.find(|u| !u.is_empty()).unwrap_or_default()
        },
        |q| in_question(&q),
    );
    let this = BTreeSet::from([url.to_owned()]);
    (last != this && *open != this).then(|| {
        let why = "it is not clear which PR the person means";
        if last.is_empty() {
            format!("{why}: the chat named none before")
        } else {
            format!("{why}: the PRs named last in the chat are not this one alone")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const PR: &str = "https://github.com/acme/site/pull/41";

    pub(super) fn ok(words: &str, before: &[&str], action: Action, text: Option<&str>) -> bool {
        let said = Said {
            words,
            before: before.to_vec(),
            ..Said::default()
        };
        refusal(&said, action, PR, text).is_none()
    }

    #[test]
    fn plain_orders_pass() {
        let link = format!("[#41 Spacing]({PR}) has no bugs");
        let chat = [link.as_str()];
        for (words, action) in [
            ("approve it", Action::Approve),
            ("PR 41 looks good, approve it", Action::Approve),
            ("41没问题，帮我 approve 一下", Action::Approve),
            ("no issues, can you approve #41?", Action::Approve),
            ("批准 41", Action::Approve),
            ("merge #41", Action::Merge),
            ("把它合并了吧", Action::Merge),
            ("Approve 41, but don't merge yet", Action::Approve),
            ("close acme/site#41", Action::Close),
            ("approve #41 and #42", Action::Approve),
            ("approve #42, #41", Action::Approve),
            ("帮我approve一下", Action::Approve),
            ("41 不错，先别合并，approve 一下", Action::Approve),
            ("approve and merge 41", Action::Merge),
            (
                "Looks good to me. Please merge it now, thanks!",
                Action::Merge,
            ),
            ("合并PR41吧", Action::Merge),
            ("麻烦把 41 关了", Action::Close),
            ("合了吧", Action::Merge),
            ("41 合了吧", Action::Merge),
            ("合了", Action::Merge),
            ("合并啦", Action::Merge),
            ("合一下", Action::Merge),
            ("直接合了", Action::Merge),
            ("41 直接合了", Action::Merge),
            ("没问题，合了吧", Action::Merge),
            ("那个 PR 我看过了，合了吧。", Action::Merge),
            ("关了吧", Action::Close),
            ("批了吧", Action::Approve),
        ] {
            assert!(ok(words, &chat, action, None), "{words}");
        }
        assert!(ok(&format!("merge {PR}"), &[], Action::Merge, None));
        assert!(ok("approve 41", &[], Action::Approve, None));
        assert!(ok(
            "label 41 as `needs docs`",
            &chat,
            Action::Label,
            Some("needs docs")
        ));
        let words = "comment on 41: don't merge before\n  Friday";
        assert!(ok(
            words,
            &chat,
            Action::Comment,
            Some("don't merge before Friday")
        ));
    }

    #[test]
    fn a_comment_may_become_a_sentence_and_nothing_else() {
        let words = format!("comment on {PR} that the spacing looks off on mobile");
        let given = |text: &str| ok(&words, &[], Action::Comment, Some(text));
        assert!(given("the spacing looks off on mobile"));
        assert!(given("The spacing looks off on mobile."));
        assert!(!given("The spacing looks off on phones."));
        assert!(!given("The spacing looks off on mobile. Please fix."));
        assert!(!given(".") && !given(""));
    }

    #[test]
    fn anything_short_of_an_order_is_refused() {
        let link = format!("[#41 Spacing]({PR}) has no bugs");
        let chat = [link.as_str()];
        for (words, action) in [
            ("ok", Action::Merge),
            ("👍", Action::Approve),
            ("41 is approved now", Action::Approve),
            ("fix the merge conflicts on 41", Action::Merge),
            ("41 有合并冲突，处理一下", Action::Merge),
            ("don't merge 41", Action::Merge),
            ("先别合并 41", Action::Merge),
            ("Approve 41, but don't merge yet", Action::Merge),
            ("approve 41", Action::Merge),
            ("merge 41 once the checks are green", Action::Merge),
            ("等 CI 绿了就合并 41", Action::Merge),
            ("should we merge 41?", Action::Merge),
            ("41 合并了吗", Action::Merge),
            ("> please merge 41\nwhat is this about", Action::Merge),
            ("approve #42", Action::Approve),
            (
                "approve https://github.com/acme/site/pull/42",
                Action::Approve,
            ),
            ("approve acme/other#41", Action::Approve),
            ("approve #42 and fix #41", Action::Approve),
            ("fix the tests of 41 and merge it", Action::Merge),
            ("修好 41 再合并", Action::Merge),
            ("我自己合并 41", Action::Merge),
            ("merge 41?", Action::Merge),
            ("approve 42, but don't merge 41", Action::Approve),
            ("取消合并 41", Action::Merge),
            ("暂停合并 41", Action::Merge),
            ("合并的事先放一放", Action::Merge),
            ("谁合并的 41", Action::Merge),
            ("为什么合并 41", Action::Merge),
            ("41 怎么合并", Action::Merge),
            ("合并 41 会怎样", Action::Merge),
            ("41 合并失败", Action::Merge),
            ("41 合并了", Action::Merge),
            ("它合并了", Action::Merge),
            ("合了吗", Action::Merge),
            ("我看过了", Action::Merge),
            ("那个 PR 我还没看过，合了吧", Action::Merge),
            ("合了吧？", Action::Merge),
            ("合了吧?", Action::Merge),
            ("已经合了吧", Action::Merge),
            ("先别合了", Action::Merge),
            ("你把 41 合并了", Action::Merge),
            ("41 好了就合并吧", Action::Merge),
            ("明天合并 41", Action::Merge),
            ("晚点合并 41", Action::Merge),
            ("cancel the merge of 41", Action::Merge),
            ("revert the merge of 41", Action::Merge),
            ("who can merge 41", Action::Merge),
            ("how do I merge 41", Action::Merge),
            ("merge 41 failed", Action::Merge),
            ("merge 41 tomorrow", Action::Merge),
            ("merge 41, tomorrow", Action::Merge),
            ("ask Bob to merge 41", Action::Merge),
            ("~~merge 41~~", Action::Merge),
            ("merge 41...", Action::Merge),
            ("41 can merge", Action::Merge),
            ("would you merge 41", Action::Merge),
            ("合并 acme/other#41吧", Action::Merge),
            ("取消关闭 41", Action::Close),
            ("who can close 41", Action::Close),
            ("approve 41 tomorrow", Action::Approve),
            ("谁批准的 41", Action::Approve),
        ] {
            assert!(!ok(words, &chat, action, None), "{words}");
        }
        assert!(!ok(
            "comment on 41 that it is fine",
            &chat,
            Action::Comment,
            Some("Looks great!")
        ));
    }

    #[test]
    fn it_must_be_clear_which_pr() {
        let two = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
        assert!(!ok("approve it", &[&two], Action::Approve, None));
        assert!(!ok("approve it", &[], Action::Approve, None));
        // The newest message with a PR counts.
        let one = format!("{PR} is ready");
        assert!(ok("approve it", &[&two, &one, "ok"], Action::Approve, None));
        assert!(!ok("approve it", &[&one, &two], Action::Approve, None));
        // What they quote says which one, also when it names none.
        let quote = |q: &str| format!("> {q}\n\napprove it");
        assert!(ok(&quote(&one), &[&two], Action::Approve, None));
        assert!(!ok(&quote("All green"), &[&one], Action::Approve, None));
        // A number alone does not say in which repository; a merge needs to know.
        assert!(!ok("merge 41", &[], Action::Merge, None));
        let other = "https://github.com/acme/api/pull/41 is green";
        assert!(!ok("approve 41", &[other, &one], Action::Approve, None));
    }

    #[test]
    fn the_repository_may_say_which() {
        let site = format!("{PR} is ready");
        let api = "https://github.com/acme/api/pull/41 and https://github.com/acme/api/pull/42";
        let chat = [site.as_str(), api];
        for words in [
            "把 site 那个 PR 合了",
            "合并 site #41",
            "merge the site PR",
            "把site的PR合了",
        ] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
        }
        for words in [
            "把 api 那个 PR 合了",
            "合并 api #41",
            "合并 site #42",
            "merge the other-site PR",
            "merge site",
            "site 合并了",
            "合并 site #41 和 api #42",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
        let two = format!("{PR} and https://github.com/acme/site/pull/43 are ready");
        assert!(!ok("把 site 那个 PR 合了", &[&two], Action::Merge, None));
        assert!(!ok("把 site 那个 PR 合了", &[], Action::Merge, None));
    }

    #[test]
    fn a_short_order_needs_one_pr_in_question() {
        let one = format!("{PR} is ready");
        let two = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
        assert!(ok("合了吧", &[&one], Action::Merge, None));
        assert!(!ok("合了吧", &[&two], Action::Merge, None));
        assert!(ok("41 合了吧", &[&two], Action::Merge, None));
        assert!(!ok("合了吧", &[], Action::Merge, None));
    }

    #[test]
    fn a_card_counts_with_its_own_pr_and_a_plain_answer() {
        let card = |q: &str, a: &str| card_refusal(q, a, Action::Merge, PR, None).is_none();
        let q = format!("Merge [#41]({PR})?");
        assert!(card(&q, "Merge") && card(&q, "合并"));
        assert!(card(&q, "Merge it as is") && card(&q, "只合并"));
        assert!(!card(&q, "Merge only if it is green"));
        assert!(!card(&q, "Leave it") && !card(&q, "Don't merge") && !card(&q, "yes"));
        assert!(!card(&q, "Merge once it is green"));
        assert!(!card(&q, "Merge #42") && card(&q, "Merge #41"));
        assert!(!card("Merge it?", "Merge"));
        let text = |t: &str| card_refusal(&q, "Comment", Action::Comment, PR, Some(t)).is_none();
        assert!(!text("Looks great!"));
    }

    #[test]
    fn a_later_word_takes_it_back() {
        for words in [
            "wait",
            "等等，先别",
            "算了",
            "等一下",
            "等下",
            "取消",
            "撤回",
            "停",
            "先放着",
            "慢着",
            "我再想想",
            "cancel that",
            "actually leave it open",
        ] {
            for action in ACTIONS {
                assert!(takes_back(words, action), "{words} {action:?}");
            }
        }
        for words in ["没问题", "thanks", "好的，谢谢", "👍"] {
            for action in ACTIONS {
                assert!(!takes_back(words, action), "{words} {action:?}");
            }
        }
        for words in [
            "再试一次",
            "再试试吧",
            "重试一下",
            "try again",
            "please retry",
        ] {
            assert!(!takes_back(words, Action::Merge), "{words}");
        }
        for words in ["再试一次测试", "明天再试", "try again tomorrow", "先别重试"] {
            assert!(takes_back(words, Action::Merge), "{words}");
        }
        // What cannot be undone waits for a card when they went on to something else.
        assert!(!takes_back("and what about the docs", Action::Approve));
        assert!(takes_back("and what about the docs", Action::Merge));
        assert!(takes_back("let me ask Bob", Action::Close));
        assert!(!takes_back("merge 42", Action::Merge));
        assert!(takes_back("close 41", Action::Merge));
        assert!(is_pr(PR) && !is_pr(&format!("{PR}/files")) && !is_pr("--help"));
    }
}
