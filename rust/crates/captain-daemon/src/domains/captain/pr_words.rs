//! Whether the person's own words ask for one thing on one PR (Luke 12/24: approving a PR took a
//! whole task). Captain reads the conversation; this is the check that does not trust it, since a
//! ticket or a PR comment can talk Captain into something. It says no when in doubt: Captain then
//! asks on a card, and a wrong no costs one click, a wrong yes a merge. So it knows what an order
//! looks like, not what spoils one: a word it does not know ("tomorrow", "谁") makes it no order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use beside::without_kept_back;
use either_or::chosen;
use except::without_left_out;
use given::is_given_to;
use held::is_held;
use in_order::is_of_the_asked;
use several::{
    HowMany, answered, is_among, is_list, is_of_the_rest, names_only_this_or_its, several,
};

pub use after_checks::{asks_for_later, once_passed};
pub use agreed::{about, agrees_to, only_merges};
pub use awaits::awaits_checks;
use both::only_about;
pub use both::{agrees_in_chat, is_aside, offers};
pub use corrected::{corrected, is_same_too};
pub use only_others::undoes;
use ranges::{TWO_OR_MORE, in_full};
use said_yes::{their_yes, waited_for};
pub use several::{is_named, is_of_others};
pub use since_green::undoes_green;
use solve::{as_order, without_solving};
pub use solve::{keeps_off, merges_and_solves, promises_to_solve, says_to_solve, solves_only};
pub use to_mend::to_mend;
use told_of_one::named_in_turn;
use usual::in_known_words;
pub use when_done::{WANTS_FIRST, holds_up, names_no_task, no_leave, speaks_of_merging};

mod after_checks;
mod agreed;
mod awaits;
mod beside;
mod both;
mod corrected;
mod either_or;
mod except;
mod given;
mod held;
mod in_order;
mod only_others;
mod own;
mod ranges;
mod said_yes;
mod several;
mod since_green;
mod solve;
mod to_mend;
mod told_of_one;
mod usual;
mod when_done;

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
    /// What Quoll wrote, also in a turn that answered something else, each with how many of `mine`
    /// came before it.
    pub answers: Vec<(usize, &'a str)>,
    /// The open PRs of the repository of the PR in question, where GitHub was asked.
    pub open: BTreeSet<String>,
    /// The PRs Quoll opened.
    pub own: BTreeSet<String>,
    /// Whether every PR Quoll has seen is in the repository of the one in question.
    pub alone: bool,
    /// The titles of those that are `open`.
    pub titles: BTreeMap<String, String>,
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
        r"please|pls|thanks|thx|ok|okay|yes|yep|as is|anyway|all the same|only|just|now|again|it|this|that|them|both|and)\b|",
        r"帮我|帮忙|给我|麻烦|谢谢|好的|这个|那个|那就|一下|(?:现在|马上)就?|仍然|直接|[请你把将给它这那吧和只都也]|👍",
    ))
});
/// What a sentence of its own may say about the PR beside the order.
static PRAISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:(?:it )?(?:looks|is|are|all) (?:good|great|fine|ok|okay|ready)(?: to me)?|",
        r"no (?:problems?|issues?|bugs?|comments?)|not bad|good|great|nice|perfect)\b|",
        r"没有?问题|没毛病|不错|看起来|看着|很好|好的|我?(?:都|已经)?看过了|我?(?:都|已经)?(?:想|考虑)(?:好|清楚)了|[好行]",
    ))
});
/// The words around a comment or a label.
static AROUND_TEXT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r#"(?i)\b(?:on|to|as|with|in|under|that|saying|a|the|add|leave|put|review)\b|一[个条句]|[出上]去|可以|[在上下里加打个条说为就按照]|["'`“”‘’「」]"#,
    )
});
/// Whom the words are for: "在 #5 回 Ana：…" with all of the text was refused (real Claude, 12/25).
static TO_SOMEBODY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:回复?|答复|告诉|\b(?:reply to|answer|tell))\s*@?[a-z][\w-]*(?:\s*的(?:问题|评论))?",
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
/// "只合 #3", "两个都合": 合 alone is a merge there. In another word ("符合 #3") the rest of that is left
/// over, and makes it no order.
static SHORT: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)合\s*(#\s*\d|\d|prs?\b|$|[，,。;；！!\n])"));
/// Takes back or holds up what was said before.
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:don['’]?t|do not|not|never|nvm|no|without|stop|wait|hold|hang on|cancel|undo|revert|scratch|leave|keep|actually|later|instead)\b|",
        r"别|不|没|勿|无需|等|算了|取消|撤|停|先|慢|再想|再看|晚点|回头",
    ))
});
/// "改主意了，#6 现在就合吧": what comes after it is what holds.
static CHANGED_MIND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:我?(?:又|还是)?改(?:变)?主意了|(?:i(?:['’]ve)? )?changed my mind)\s*[，,。.;；:：！!]",
    )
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
            regex(r"(?i)\b(comment|reply|post|send|say|write)\b|评论|留言|回复|回一句|写|发|贴")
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
    in_known_words(own.collect::<Vec<_>>().join("\n"))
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

/// What a card shows, squeezed, as it stands and with the marks of its quotes taken off: Quoll puts a
/// comment on a card as a quote, and none of its lines was found (real Claude, 12/25).
fn shown(card: &str) -> [String; 2] {
    let lines = card.lines().map(|l| {
        let l = l.trim_start();
        l.strip_prefix('>').unwrap_or(l)
    });
    let unquoted = lines.collect::<Vec<_>>().join("\n");
    [squeezed(card), squeezed(&unquoted)]
}

/// Every PR address in `text`.
#[must_use]
pub fn urls(text: &str) -> BTreeSet<String> {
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
    let text = replaced(&GLUED, &once(&once(text)), "$1$3 $2$4");
    let text = replaced(&IN_TURN, &text, "$1$2");
    replaced(&SHORT, &text, "合并 $1")
}

/// "先合 #6，再合 #7": in which order, and nothing about when.
static IN_TURN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)(?:先|再|接着|然后|接下来)\s*(?:再\s*)?(合)|\b(?:and )?then (merge)\b")
});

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
    let own = without_solving(&own_lines(later), action);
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
        r"(?i)(^|[^\w./-])(?:{owner}/)?{name}\s*(?:'s|’s|的|那个|这个)?\s*(#\s*\d|(?:prs?|pull requests?)\b|[那这]?\s*(?:{TWO_OR_MORE})\s*个|[那这]?俩)"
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
    let mut known: BTreeSet<String> = said.before.iter().flat_map(|t| urls(t)).collect();
    known.extend(said.open.iter().cloned());
    let mut words = in_full(&as_order(&own_lines(said.words), action), &known);
    if text.is_none() {
        words = only_about(&words, action);
    }
    if action == Action::Merge {
        words = without(&CHANGED_MIND, &words);
    }
    let mut said_yes = None;
    if action == Action::Merge
        && let Some((who, rest)) = their_yes(&words)
    {
        (said_yes, words) = (Some(who), rest);
    }
    if let Some(text) = text {
        // It is theirs only word for word, and what it says is no order of its own.
        let all_words = squeezed(&words);
        let Some(given) = find_text(&all_words, text) else {
            return Some("the person did not write this text, word for word".to_owned());
        };
        words = all_words.replacen(given, " ", 1);
        if action == Action::Comment {
            words = replaced(&TO_SOMEBODY, &words, "回复 ");
        }
    }
    let words = if action == Action::Merge {
        own::numbered(&words, said)
    } else {
        words
    };
    let Some(words) = without_left_out(&without_solving(&words, action), url) else {
        return Some("the person's words leave this PR out, or may do so".to_owned());
    };
    if action == Action::Merge && own::is_ordered(&words, said, url) {
        return None;
    }
    let words = without_kept_back(&words, action, url);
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
    let names_none = how_many.is_none() && numbers(&words, &BTreeSet::new()).is_empty();
    if names_none
        && urls(&words).is_empty()
        && said.own.contains(url)
        && said_yes.is_some_and(|who| waited_for(&said.before, &who, url))
    {
        return None;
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
    let about = match text {
        Some(text) => match around_text(question, text) {
            Some(about) => about,
            None => return Some("the card they answered does not show this text".to_owned()),
        },
        None => question.to_owned(),
    };
    let one_of_two = text.is_none().then(|| chosen(question, answer, action));
    let one_of_two = one_of_two.flatten();
    let question = one_of_two.as_deref().unwrap_or(question);
    let of_it = is_card_of(&about, url)
        || (text.is_none() && is_named(question, url) && is_list(question, action));
    if !of_it {
        return Some(
            "the card they answered names other PRs, and does not say how many it is for"
                .to_owned(),
        );
    }
    let answer = &in_full(answer, &urls(question));
    let Some(answer) = &without_left_out(answer, url) else {
        return Some("their answer to the card leaves this PR out, or may do so".to_owned());
    };
    let answer = without_kept_back(&without_solving(answer, action), action, url);
    let Some(answer) = answered(question, &answer) else {
        return Some(UNCLEAR.to_owned());
    };
    // Quoll's own button: "Ines 已同意，合并 #1" (real Claude, 12/25).
    let answer = match their_yes(&answer) {
        Some((_, rest)) if action == Action::Merge => rest,
        _ => answer,
    };
    let plain = action.asked_for(&answer) && is_plain(&answer, action);
    let this = names_only_this_or_its(question, &answer, url) && is_given_to(&answer, action, url);
    (!plain || !this).then(|| UNCLEAR.to_owned())
}

/// What the card `question` says around `text`; `None` when it does not show it word for word. What
/// a comment itself names is not what the card is about.
fn around_text(question: &str, text: &str) -> Option<String> {
    let found = |card: &String| Some(card.replacen(find_text(card, text)?, " ", 1));
    shown(question).iter().find_map(found)
}

/// Whether the person clicked the one choice of the card `question` that posts `text` on the PR at
/// `url`: it shows the text, and every other choice says no. Quoll words these buttons itself, and
/// "就这样发" and "发表评论" were refused after the click (real Claude, 12/25): no list of words keeps
/// up with that.
#[must_use]
pub fn is_the_yes(question: &str, options: &[String], answer: &str, url: &str, text: &str) -> bool {
    let Some(about) = around_text(question, text).filter(|a| is_card_of(a, url)) else {
        return false;
    };
    let answer = answer.trim();
    let (no, yes): (Vec<&str>, Vec<&str>) =
        (options.iter().map(|o| o.trim())).partition(|o| matches(&NOT, o));
    let offers = |t: &str| Action::Comment.asked_for(&spaced(t));
    !no.is_empty() && yes == [answer] && (offers(&about) || offers(answer))
}

/// Whether the card `question` is about the PR at `url` and no other.
#[must_use]
pub fn is_card_of(question: &str, url: &str) -> bool {
    urls(question) == BTreeSet::from([url.to_owned()])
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
    let in_repo = |prs: &mut BTreeSet<String>| {
        prs.retain(|u| !repo_named || u.starts_with(&format!("https://{repo}/pull/")));
    };
    let in_question = |t: &str| {
        let mut prs = urls(t);
        in_repo(&mut prs);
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
    if let Some(HowMany::Count(n)) = how_many
        && action == Action::Merge
        && let Some(these) = is_of_the_asked(n, said, url)
    {
        return (!these).then(|| OTHER.to_owned());
    }
    if let Some(how) = how_many {
        let mut chat = match (quoted(said.words), how) {
            (Some(q), _) => vec![urls(&q)],
            (None, HowMany::All) => named_in_turn(said),
            (None, _) => said.before.iter().rev().map(|t| urls(t)).collect(),
        };
        chat.iter_mut().for_each(in_repo);
        return (!is_among(how, chat.into_iter(), open, url)).then(|| {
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
        // Their own new PR, not named with its address yet: they give its number, and every
        // PR here is of one repository. In a new chat Quoll has opened none, and what its sources see
        // says so.
        let here = format!("https://{repo}/pull/");
        let only_repo = said.open.contains(url)
            && self::numbers(said.words, &said.open).iter().any(this)
            && (said.alone || !said.own.is_empty())
            && (said.own.iter().chain(&in_chat)).all(|u| u.starts_with(&here));
        let known = same.next().is_some() || open.contains(url) || only_repo;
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
mod tests;
