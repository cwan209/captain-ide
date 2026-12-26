//! "那三个按顺序都合了吧", "merge both": one order for all of the PRs spoken of, without a number.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::after_checks::once_passed;
use super::beside::plain_question;
use super::ranges::{TWO_OR_MORE, TWO_TO_TWELVE, counted, in_full};
use super::{
    Action, BARE, NOT, NUMBER, PRAISE, Said, URL, all, is_plain, matches, own_lines, regex, spaced,
    urls, without,
};

/// How many PRs an order is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HowMany {
    /// "those three".
    Count(usize),
    /// "all of them".
    All,
    /// "the rest", "the other two": of the PRs the chat named, those still open.
    Rest(Option<usize>),
}

fn with_numbers(pattern: &str) -> String {
    pattern
        .replace("%EN%", TWO_TO_TWELVE)
        .replace("%N%", TWO_OR_MORE)
}

/// "those three", "2 PRs", "那三个 PR". A digit alone is the number of a PR: "merge #2" was an order
/// for both of two PRs, and none at all for #2 when it was the only one.
static COUNTED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(&with_numbers(concat!(
        r"(?i)\b(?:all |both )?(?:of )?(?:the |these |those )?(%EN%)(?: of them)?(?: prs| pull requests)?\b(?:\s*都)?|",
        r"\b(?:(?:all|both) (?:of )?(?:(?:the|these|those) )?|(?:the|these|those) )([2-9]|[1-9]\d)(?: of them)?(?: prs| pull requests)?\b(?:\s*都)?|",
        r"\b([2-9]|[1-9]\d)(?: of them| prs| pull requests)\b(?:\s*都)?|",
        r"[那这]?\s*(%N%)\s*个\s*(?:prs?|pull requests?)?",
    )))
});
/// "both" also counts.
static BOTH: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\bboth(?: of them| prs| pull requests)?\b|[那这]?俩"));
static ALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:all of them|them all|all (?:the |these |those )?(?:prs|pull requests)|them|all)\b|全部|全都|都",
    )
});
/// "The other PR" is one, so it counts only when one is left.
static REST: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(&with_numbers(concat!(
        r"(?i)\b(?:the )?(remaining|other) (?:pr|pull request|one)\b|",
        r"\b(?:all )?(?:of )?(?:the )?(?:rest|remaining|others)\b(?: (%EN%|[2-9]|[1-9]\d)\b)?(?: of (?:them|the prs)| ones)?(?: prs| pull requests)?\b|",
        r"\b(?:all )?(?:of )?(?:the )?other (?:(%EN%|[2-9]|[1-9]\d)\b(?: ones| prs| pull requests)?|(?:ones|prs|pull requests))\b|",
        r"\b(?:the )?(other)\b|",
        r"(?:剩下|其余|余下|其他)的?\s*(?:(%N%)\s*个|几个)?\s*(?:prs?\b|pull requests?\b)?",
    )))
});
/// How the several are to be done; nothing about whether or when.
static ORDERLY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:in (?:that |this )?order|one by one|one after (?:the other|another))\b|按照?\s*(?:这个|该有的|正确的|上面的|你(?:说|列|给|排)的|你的)?\s*顺序|依次|挨个|逐个|一个个|一起|都",
    )
});
/// One PR beside the several.
static ONE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\b(?:it|this|that)\b|它|这个|那个"));

/// `words`, with spaces between English and Chinese, as an order for several PRs: `#` stands for
/// them. `None` when it is for one, names a PR itself, or gives different PRs different orders.
pub(super) fn several(words: &str) -> Option<(String, HowMany)> {
    if matches(&URL, words) {
        return None;
    }
    let count = |c: &regex::Captures<'_>| {
        let word = c.iter().skip(1).flatten().next()?.as_str().to_lowercase();
        match word.as_str() {
            "remaining" | "other" => Some(1),
            word => counted(word),
        }
    };
    let mut found = None;
    let mut left = words.to_owned();
    for (re, how) in [
        (&REST, Some(HowMany::Rest(None))),
        (&COUNTED, None),
        (&BOTH, Some(HowMany::Count(2))),
        (&ALL, Some(HowMany::All)),
    ] {
        let re = all(re)?;
        let mut hits = re.captures_iter(&left);
        let Some(hit) = hits.next() else { continue };
        if hits.next().is_some() {
            return None;
        }
        found = Some(match how {
            Some(HowMany::Rest(_)) => HowMany::Rest(count(&hit)),
            Some(how) => how,
            None => HowMany::Count(count(&hit)?),
        });
        left = re.replace(&left, " # ").into_owned();
        break;
    }
    let left = without(&ORDERLY, &left);
    let both = Action::Merge.asked_for(&left) && Action::Close.asked_for(&left);
    // A number that is left names a PR; a second "both" or "all" may be about others.
    let more = [&BARE, &ONE, &REST, &COUNTED, &BOTH, &ALL];
    if both || more.iter().any(|re| matches(re, &left)) {
        return None;
    }
    found.map(|how| (left, how))
}

/// The count in `words` that stands beside the numbers of its PRs, and the words without it.
pub(super) fn count_beside(words: &str) -> Option<(String, usize)> {
    let re = all(&COUNTED)?;
    let hit = re.captures(words)?;
    let n = counted(&hit.iter().skip(1).flatten().next()?.as_str().to_lowercase())?;
    Some((re.replace(words, " ").into_owned(), n))
}

/// The number of a point in a list: "4. ", "4) ", "4、", also in the middle of a line: "两件事，不要叠在
/// 一起：1) …；2) …" held up a #1 that they had never spoken of (real Claude, 12/26). "先别合：41、42" is
/// no list of points.
static POINT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?m)^[ \t]*\d+(?:[.)][ \t]|[、）．])|[：:；;。][ \t]*\d+(?:[.)][ \t]|[）．])")
});

/// How a card begins to ask.
static MAY_I: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:(?:shall|should|may|can) (?:i|we)\b|do you want (?:me|us) to\b|ok(?:ay)? to\b|要不要|是否|可以|要)",
    )
});

/// The `answer` to the card `question` with `#` for the PRs it counts: "Merge both" is one of the
/// choices on a card for two. `None` when it counts others.
pub(super) fn answered(question: &str, answer: &str) -> Option<String> {
    let answer = spaced(answer);
    match several(&answer) {
        // "合并 #21 到 #30 这十个": all named, and counted as well (real Claude, 12/26).
        None => match count_beside(&answer) {
            Some((words, n)) if n == prs_by_number(&words).len() => Some(words),
            _ => Some(answer),
        },
        Some((words, HowMany::All)) => Some(words),
        Some((words, HowMany::Count(n))) => (n == asked_about(question).len()).then_some(words),
        Some((_, HowMany::Rest(_))) => None,
    }
}

/// Whether the numbers in the `answer` to the card `question`, if it has any, are those of PRs on that
/// card, the one at `url` among them. "Merge #2 and #3" was the choice on a card for these two, and
/// refused for both of them (real Claude, 12/25).
pub(super) fn names_only_this_or_its(question: &str, answer: &str, url: &str) -> bool {
    let prs = asked_about(question);
    let of = |u: &str| u.rsplit('/').next().unwrap_or_default().to_owned();
    let on_card: Vec<String> = prs.iter().map(|u| of(u)).collect();
    let named = found(&BARE, answer);
    let this = of(url);
    // Two repositories may have the same number.
    let alone = on_card.iter().filter(|n| **n == this).count() == 1;
    named.is_empty()
        || (alone
            && named.contains(this.as_str())
            && named.iter().all(|n| on_card.iter().any(|c| c == n)))
}

/// "合不合？" asks whether; the 不 in it is no "not".
static WHETHER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        "合不合并?|要不要|能不能|可不可以|好不好|行不行|是不是|有没有|该不该|对不对|会不会|用不用",
    )
});

/// How many messages back a "not yet" that names no PR may still be about one of the rest.
const LATELY: usize = 5;

/// Whether the person said "not yet" about `url` in `mine`, their messages before the order. "43 先别合"
/// and then "其余的都合了吧": 43 is open and named in the chat, and just what they do not mean
/// (exploratory TQ99, 12/24). An order that names 43 lifts it, and so does an answer to a card.
///
/// A number without `#` may be one of anything. Their first wish said "先给我看计划" and had a point
/// "4.", and so #4, opened an hour later, was "held up" (real Claude, 12/25). It is the PR's only when
/// the chat had named that before, or they speak of merging.
pub(super) fn is_held(how: HowMany, said: &Said<'_>, url: &str) -> bool {
    // "Those three" counts it.
    if matches!(how, HowMany::Count(_)) {
        return false;
    }
    let number = url.rsplit('/').next().unwrap_or_default();
    let named_before = |m: &str| {
        let at = said.before.iter().rposition(|b| *b == m);
        let earlier = said.before.iter().take(at.unwrap_or(said.before.len()));
        earlier.into_iter().any(|b| urls(b).contains(url))
    };
    let this = BTreeSet::from([url.to_owned()]);
    said.mine.iter().rev().enumerate().any(|(ago, said)| {
        let m = in_full(said, &this);
        let m = m.as_str();
        if !matches(
            &NOT,
            &without(&PRAISE, &spaced(&without(&WHETHER, &own_lines(m)))),
        ) {
            return false;
        }
        // Also in what they quote or answer: "Merge <url>?" and "Leave it".
        let prs = urls(m);
        let rest = without(&POINT, &without(&URL, m));
        let numbers = found(&BARE, &rest);
        let merges = rest.contains('合') || rest.to_lowercase().contains("merge");
        if prs.is_empty() && numbers.is_empty() {
            return merges && ago < LATELY && matches!(how, HowMany::Rest(_));
        }
        prs.contains(url)
            || prs_by_number(&rest).contains(number)
            || (numbers.contains(number) && (merges || named_before(said)))
    })
}

fn found<'a>(re: &LazyLock<Option<Regex>>, text: &'a str) -> BTreeSet<&'a str> {
    let hits = all(re).into_iter().flat_map(|r| r.find_iter(text));
    hits.map(|m| m.as_str()).collect()
}

/// The numbers of "#41", "PR 41" and "acme/site#41" in `text`.
pub(super) fn prs_by_number(text: &str) -> BTreeSet<String> {
    let hits = all(&NUMBER).into_iter().flat_map(|r| r.captures_iter(text));
    hits.map(|c| c[2].to_owned()).collect()
}

/// Whether `url` is one of "the rest". `named`: every PR the chat named. Nobody says which these are,
/// so only Quoll's own count, and all that are open and named must be its own: a colleague's PR that
/// was once spoken of is not merged along. Of another repository only Quoll's own are known to be open
/// or not: with those the rest may be in two ("其余的都合了吧" was refused 4 times of 4, real Claude,
/// 12/26).
pub(super) fn is_of_the_rest(
    count: Option<usize>,
    named: &BTreeSet<String>,
    said: &Said<'_>,
    url: &str,
) -> bool {
    let rest: BTreeSet<&String> = named.intersection(&said.open).collect();
    // Those of another repository may be open too.
    let repo = url.rsplit_once('/').map_or(url, |(repo, _)| repo);
    let here = |u: &String| u.rsplit_once('/').is_some_and(|(r, _)| r == repo);
    let elsewhere = named.iter().filter(|u| !here(u));
    let (ours, others): (Vec<&String>, Vec<&String>) =
        elsewhere.partition(|u| said.own.contains(*u));
    let left = rest.len()
        + ours
            .iter()
            .filter(|u| said.titles.contains_key(**u))
            .count();
    rest.iter().any(|u| *u == url)
        && others.is_empty()
        && rest.iter().all(|u| said.own.contains(*u))
        && count.is_none_or(|n| n == left)
}

/// The sentence of `question` with the first question mark, up to that.
pub(super) fn asked_sentence(question: &str) -> Option<&str> {
    static MARK: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[?？]"));
    // Not one inside an address or a PR's title.
    static LINK: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"\[[^\]\n]*\]\([^)\s]*\)|https?://[^\s)?？]+"));
    let links = all(&LINK)?;
    let at = all(&MARK)?
        .find_iter(question)
        .map(|m| m.start())
        .find(|at| !links.find_iter(question).any(|l| l.range().contains(at)))?;
    let before = question.get(..at)?;
    before.rsplit(['。', '！', '!', '；', ';', '\n']).next()
}

/// The PRs the card `question` asks about: those its question names, by address or by number. What
/// it says about them may name another one ("#3 is built on both"), which made the whole card count
/// for nothing (real Claude, 12/25). All of them where the question names none.
pub(super) fn asked_about(question: &str) -> BTreeSet<String> {
    let every = urls(question);
    let question = in_full(question, &every);
    let Some(asked) = asked_sentence(&question) else {
        return every;
    };
    let by_address = urls(asked);
    if !by_address.is_empty() {
        return by_address;
    }
    let numbers = prs_by_number(asked);
    let of = |n: &String| -> Vec<&String> {
        let end = format!("/{n}");
        every.iter().filter(|u| u.ends_with(&end)).collect()
    };
    // One it gives no address for, or a number of two repositories, leaves open what is meant.
    if numbers.is_empty() || numbers.iter().any(|n| of(n).len() != 1) {
        return every;
    }
    numbers.iter().flat_map(of).cloned().collect()
}

/// Whether the card `question` asks about the PR at `url`, alone or among others.
#[must_use]
pub fn is_named(question: &str, url: &str) -> bool {
    asked_about(question).contains(url)
}

/// Whether the card `question` asks about PRs, and the one at `url` is none of them.
#[must_use]
pub fn is_of_others(question: &str, url: &str) -> bool {
    let prs = asked_about(question);
    !prs.is_empty() && !prs.contains(url)
}

/// Whether `question` asks for `action` on several PRs and says which: how many, with as many listed
/// (the list may be cut short where the card is shown, the number is not), or each by its number,
/// "Merge #1 and #2?". What else the card says about them, before or after its question, does not
/// matter: one that added that both were checked was refused after the click (real Claude, 12/25).
pub(super) fn is_list(question: &str, action: Action) -> bool {
    let prs = asked_about(question);
    let question = &in_full(question, &urls(question));
    let asked = asked_sentence(question);
    let in_question = asked.map(urls).unwrap_or_default();
    let asked = plain_question(asked.unwrap_or(question));
    // What it waits for is kept beside the click (`service/pr_after.rs`).
    let asked = once_passed(&asked).unwrap_or(asked);
    let asked = without(&MAY_I, &without(&URL, &asked));
    let asked =
        asked.trim_end_matches(|c: char| c.is_whitespace() || "-*、,，.。;；:：?？吗".contains(c));
    let asked = spaced(asked);
    let words = match several(&asked) {
        Some((words, HowMany::Count(n))) if n == prs.len() => words,
        Some(_) => return false,
        None => {
            let of = |u: &String| u.rsplit('/').next().unwrap_or_default().to_owned();
            // Two repositories may have the same number.
            let numbers: BTreeSet<String> = prs.iter().map(of).collect();
            let named = prs_by_number(&asked);
            // Or by their addresses, "Merge <url>?".
            let by_address = named.is_empty() && !in_question.is_empty();
            if numbers.len() != prs.len() || !(by_address || named == numbers) {
                return false;
            }
            // "#1 和 #3 这 2 个 PR": both named and counted.
            match count_beside(&asked) {
                Some((words, n)) if n == prs.len() => without(&ORDERLY, &words),
                Some(_) => return false,
                None => without(&ORDERLY, &asked),
            }
        }
    };
    let asked = words.replace(['?', '？'], " ").replace('吗', " ");
    // "Merge #1 and close #2?": a click on "Merge" does not say which.
    let opposite = [
        (Action::Merge, Action::Close),
        (Action::Close, Action::Merge),
    ]
    .iter()
    .any(|(a, b)| *a == action && b.asked_for(&asked));
    action.asked_for(&asked) && !opposite && is_plain(&asked, action)
}

/// Whether `url` is one of the PRs meant. `chat`: the PRs each message named, the newest first;
/// `open`: all those open in the repository they named.
pub(super) fn is_among(
    how: HowMany,
    chat: impl Iterator<Item = BTreeSet<String>>,
    open: &BTreeSet<String>,
    url: &str,
) -> bool {
    let mut met = BTreeSet::new();
    let mut chat = chat.filter(|prs| !prs.is_empty()).peekable();
    while let Some(prs) = chat.next() {
        met.extend(prs);
        let enough = match how {
            HowMany::Count(n) => met.len() >= n,
            // Nobody says "all" of one: a word about #1 came after the list that has it (real
            // Claude, 12/26).
            HowMany::All => met.len() > 1 || !chat.peek().is_some_and(|b| b.is_superset(&met)),
            HowMany::Rest(_) => true,
        };
        if enough {
            break;
        }
    }
    let these = |prs: &BTreeSet<String>| {
        prs.contains(url)
            && match how {
                HowMany::Count(n) => prs.len() == n,
                HowMany::All => true,
                HowMany::Rest(_) => false,
            }
    };
    these(&met) || these(open)
}

#[cfg(test)]
#[path = "several_tests.rs"]
mod tests;
