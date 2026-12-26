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
mod tests {
    use super::super::tests::{PR, ok};
    use super::super::{Said, refusal};
    use super::*;

    const API: &str = "https://github.com/acme/api/pull/7";

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    #[test]
    fn one_order_may_be_for_all_of_them() {
        let three = format!("{PR}, {} and {} are ready", site(42), site(43));
        for words in [
            "那三个按顺序都合了吧",
            "那三个 PR 都合了吧",
            "把这三个合了",
            "把 3 个都合并",
            "site 那三个按顺序都合了吧",
            "都合了吧",
            "全部合并",
            "merge all three",
            "merge those three PRs in order",
            "please merge them all",
            "merge them",
            "approve and merge all of them",
        ] {
            assert!(ok(words, &[&three, "ok"], Action::Merge, None), "{words}");
        }
        for words in [
            "那两个都合了吧",
            "merge both",
            "第三个合了吧",
            "前三个合了吧",
            "三个里合一个",
            "那三个都合了",
            "都合了吗",
            "都合了吧？",
            "三个小时后合并",
            "那三个都先别合",
            "除了 41 都合了吧",
            "都合了吧，41 关掉",
            "merge them, close it",
            "merge all three tomorrow",
            "merge the two green ones",
            "merge the third",
            "merge three of them if green",
            "approve all three, merge those two",
            "merge two, close the other three",
            "api 那三个都合了吧",
        ] {
            assert!(!ok(words, &[&three], Action::Merge, None), "{words}");
        }
        assert!(!ok("merge all three", &[], Action::Merge, None));
        // Told one at a time, they count together; a fourth makes it unclear.
        let (a, b, c) = (site(42), site(43), format!("{PR} is ready"));
        let words = "那三个都合了吧";
        assert!(ok(words, &[&c, &a, &b], Action::Merge, None));
        assert!(!ok(
            words,
            &[&c, &a, &format!("{API} {b}")],
            Action::Merge,
            None
        ));
        // Without a number, only the newest message.
        assert!(!ok("都合了吧", &[&c, &a], Action::Merge, None));
        // One of the list came up once more after it: the list is still what they mean.
        let words = "看过了，现在都合了吧，有冲突你解决";
        assert!(ok(words, &[&three, &a], Action::Merge, None));
        assert!(!ok(words, &[&three, &a, API], Action::Merge, None));
        assert!(!ok(words, &[&three, API, &a], Action::Merge, None));
        // Others' PRs do not count when they name the repository.
        let words = "site 那三个都合了吧";
        assert!(ok(words, &[&three, API], Action::Merge, None));
    }

    #[test]
    fn a_digit_is_a_pr_unless_it_counts() {
        let given = |words: &str, chat: &[u32]| {
            let urls: Vec<String> = chat.iter().map(|n| site(*n)).collect();
            let before = urls.join(" and ");
            let said = Said {
                words,
                before: vec![&before],
                ..Said::default()
            };
            let yes = |n: &&u32| refusal(&said, Action::Merge, &site(**n), None).is_none();
            chat.iter().filter(yes).copied().collect::<Vec<_>>()
        };
        for words in [
            "merge #2",
            "merge 2",
            "merge PR 2",
            "合并 #2",
            "把 2 合并了",
        ] {
            for chat in [&[2][..], &[2, 5], &[2, 5, 7]] {
                assert_eq!(given(words, chat), [2], "{words} {chat:?}");
            }
            assert!(given(words, &[5, 7]).is_empty(), "{words}");
        }
        for words in [
            "merge 2 PRs",
            "merge the 2",
            "merge those 2 PRs",
            "把 2 个都合并",
        ] {
            assert_eq!(given(words, &[2, 5]), [2, 5], "{words}");
            assert!(given(words, &[2, 5, 7]).is_empty(), "{words}");
        }
    }

    #[test]
    fn what_is_open_in_the_repository_may_settle_it() {
        let yes = |words: &str, before: &[&str], open: &[u32]| {
            let said = Said {
                words,
                before: before.to_vec(),
                open: open.iter().map(|n| site(*n)).collect(),
                ..Said::default()
            };
            refusal(&said, Action::Merge, PR, None).is_none()
        };
        let two = format!("{PR} and {}", site(42));
        for before in [&[][..], &[API][..], &[two.as_str()][..]] {
            assert!(yes("把 site 那个 PR 合了", before, &[41]));
            assert!(!yes("把 site 那个 PR 合了", before, &[41, 42]));
            assert!(!yes("把 site 那个 PR 合了", before, &[42]));
        }
        assert!(yes("site 那三个都合了吧", &[], &[41, 42, 43]));
        assert!(!yes("site 那三个都合了吧", &[], &[41, 42]));
        assert!(yes("合并 site #41", &[], &[41, 42]));
        // They did not name it: what is open there says nothing.
        for words in ["合了吧", "merge 41", "那三个都合了吧", "都合了吧"] {
            assert!(!yes(words, &[], &[41]), "{words}");
            assert!(!yes(words, &[], &[41, 42, 43]), "{words}");
        }
    }

    /// Real Claude, 12/25: one sentence and seven clicks merged four of five PRs.
    #[test]
    fn the_rest_are_those_named_and_still_open() {
        let yes = |words: &str, before: &[&str], open: &[u32], own: &[u32]| {
            let all = |n: &[u32]| n.iter().map(|n| site(*n)).collect();
            let said = Said {
                words,
                before: before.to_vec(),
                open: all(open),
                own: all(own),
                ..Said::default()
            };
            refusal(&said, Action::Merge, PR, None).is_none()
        };
        let (a, b, done) = (format!("{PR} is ready"), site(42), site(40));
        let chat = [done.as_str(), &a, &b, "ok"];
        let own = [40, 41, 42];
        for words in [
            "剩下的 PR 按该有的顺序都合并了吧",
            "剩下的都合了吧",
            "其余的按顺序合并吧",
            "把剩下的两个都合了",
            "merge the rest",
            "please merge the remaining two PRs in order",
            "merge all the others",
            "merge the other PRs",
            "merge the other 2",
            "merge the other two PRs",
        ] {
            assert!(yes(words, &chat, &[41, 42], &own), "{words}");
            // Where GitHub was not asked, nothing says what is open.
            assert!(!yes(words, &chat, &[], &own), "{words}");
            // One of them is somebody else's.
            assert!(!yes(words, &chat, &[41, 42], &[40, 41]), "{words}");
            assert!(!yes(words, &[&a, API, &b], &[41, 42], &own), "{words}");
            // Already merged, or never spoken of.
            assert!(!yes(words, &chat, &[42], &own), "{words}");
            assert!(!yes(words, &[&done, &b], &[41, 42], &own), "{words}");
        }
        for words in [
            "merge the other PR",
            "merge the other one",
            "merge the other",
            "merge the remaining PR",
            "剩下的三个都合了吧",
            "剩下的都合了吗",
            "剩下的都合并了",
            "剩下的先别合",
            "剩下的明天合并",
            "剩下的里面绿的都合了吧",
            "剩下的合并，41 关掉",
            "剩下的冲突处理一下再合并",
            "merge the rest tomorrow",
            "merge the rest?",
        ] {
            assert!(!yes(words, &chat, &[41, 42], &own), "{words}");
        }
        for words in ["merge the other PR", "merge the other one"] {
            assert!(yes(words, &chat, &[41], &own), "{words}");
        }
    }

    #[test]
    fn a_pr_they_held_up_is_none_of_the_rest() {
        let given = |words: &str, mine: &[&str]| {
            let all: BTreeSet<String> = [41, 42, 43].map(site).into();
            let ready = format!("{} {} {}", site(41), site(42), site(43));
            let mut before = vec![ready.as_str()];
            before.extend(mine);
            let said = Said {
                alone: false,
                titles: std::collections::BTreeMap::new(),
                words,
                before,
                mine: mine.to_vec(),
                open: all.clone(),
                own: all.clone(),
                answers: vec![],
            };
            let yes = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
            [41, 42, 43].into_iter().filter(yes).collect::<Vec<_>>()
        };
        let card = format!(
            "Answer to your question a_1:\n> Merge {}?\nLeave it",
            site(43)
        );
        for words in ["其余的都合了吧", "剩下的都合并", "merge the rest"] {
            for held in ["43 先别合", "don't merge #43 yet", "#43 等 CI", &card] {
                assert_eq!(given(words, &[held, "ok"]), [41, 42], "{words} {held}");
            }
            // Which one is not said.
            assert!(given(words, &["这个先别合"]).is_empty(), "{words}");
            for fine in ["43 没问题", "不用改名", "先看看日志", "#43 合不合？"] {
                assert_eq!(given(words, &[fine]), [41, 42, 43], "{words} {fine}");
            }
        }
        // Said before there was such a PR, or the number of a point.
        for words in ["剩下的 PR 都合并了吧", "都合了吧"] {
            let wish = "先给我看计划。\n42. 导出\n43、不要改名";
            assert_eq!(given(words, &[wish, "ok"]), [41, 42, 43], "{words}");
        }
        let wish = "bits 两件事，两个 PR，不要叠在一起：42) hhmm 带秒；43）名字变短";
        assert_eq!(given("都合了吧，有冲突就解掉", &[wish]), [41, 42, 43]);
        let held = "先别合：42、43";
        assert_eq!(given("都合了吧，有冲突就解掉", &[held]), [41]);
        for words in ["都合了吧", "merge them all"] {
            assert_eq!(given(words, &["43 先别合"]), [41, 42], "{words}");
        }
        let words = "那三个都合了吧";
        assert_eq!(given(words, &["43 先别合"]), [41, 42, 43]);
    }

    #[test]
    fn the_rest_may_be_in_two_repositories() {
        let given = |words: &str, not_own: Option<&str>| {
            let here: BTreeSet<String> = [41, 42].map(site).into();
            let every: BTreeSet<String> = here.iter().cloned().chain([API.to_owned()]).collect();
            let ready = format!("{} {} {API}", site(41), site(42));
            let said = Said {
                alone: false,
                words,
                before: vec![&ready, "先别合：#41"],
                mine: vec!["先别合：#41"],
                open: here,
                own: (every.iter())
                    .filter(|u| Some(u.as_str()) != not_own)
                    .cloned()
                    .collect(),
                titles: every.iter().map(|u| (u.clone(), String::new())).collect(),
                answers: vec![],
            };
            [41, 42].map(|n| refusal(&said, Action::Merge, &site(n), None).is_none())
        };
        assert_eq!(given("其余的都合了吧", None), [false, true]);
        assert_eq!(given("其余的都合了吧", Some(API)), [false, false]);
        assert_eq!(given("其余的都合了吧", Some(&site(42))), [false, false]);
        assert_eq!(given("剩下的四个都合了吧", None), [false, false]);
    }

    #[test]
    fn a_card_may_list_the_prs_it_counts() {
        use super::super::card_refusal;
        let yes = |question: &str, answer: &str| {
            card_refusal(question, answer, Action::Merge, PR, None).is_none()
        };
        let (b, c) = (site(42), site(43));
        for question in [
            format!("按这个顺序合并这 3 个 PR 吗？{PR} 、{b} 、{c}"),
            format!("Merge these 3 PRs in this order?\n- {PR}\n- {b}\n- {c}"),
            format!("合并这三个 PR？\n{b}\n{PR}\n{c}"),
            format!("合并 #41 和 #42 吗？\n{PR}\n{b}"),
            format!("Merge #41 and #42? {PR} {b}"),
        ] {
            assert!(
                yes(&question, "合并") && yes(&question, "Merge"),
                "{question}"
            );
            assert!(!yes(&question, "先不合") && !yes(&question, "Merge #42"));
        }
        // The card and the choices of the real run.
        let real = format!(
            "要合并 #41 和 #42 吗？[#41 categories 加 --csv]({PR}) 和 [#42 reservations]({b}) 都检查过，与 main 没有冲突，互不依赖。"
        );
        for fine in ["两个都合并", "只合并 #41", "合并", "都合并", "Merge both"] {
            assert!(yes(&real, fine), "{fine}");
        }
        for no in ["只合并 #42", "都先不合并", "三个都合并", "剩下的都合并"] {
            assert!(!yes(&real, no), "{no}");
        }
        // What it says about them may name another PR.
        for (question, others) in [
            (
                format!("合并 #41 吗？它和 #42 一起检查过 {PR} {b}"),
                vec![&b],
            ),
            (
                format!("合并 #41 和 #42 吗？{PR} {b}\n[#43 fees]({c}) 叠在它们上面"),
                vec![&c],
            ),
            (format!("Merge {PR}? {b} builds on it"), vec![&b]),
        ] {
            assert!(yes(&question, "合并"), "{question}");
            for url in others {
                let no = card_refusal(&question, "合并", Action::Merge, url, None);
                assert!(no.is_some(), "{question}");
            }
        }
        for question in [
            format!("合并这 2 个 PR 吗？{PR} {b} {c}"),
            format!("合并这些 PR 吗？{PR} {b}"),
            format!("合并 #41 和 #43 吗？{PR} {b}"),
            format!("Merge #41 on top of #42? {PR} {b}"),
            format!("Shall I merge #41 and close #42? {PR} {b}"),
            format!("合并 #42，关闭 #41 吗？{PR} {b}"),
            format!("#41 和 #42 都好了。先看看吗？{PR} {b}"),
            format!("Merge {b}? It builds on {PR}"),
            format!("关闭这两个 PR 吗？{PR} {b}"),
            format!("合并这两个 PR 吗？{b} {c}"),
            format!("这两个 PR 先别合并？{PR} {b}"),
        ] {
            assert!(!yes(&question, "合并"), "{question}");
        }
    }

    #[test]
    fn a_choice_on_a_card_may_name_its_prs() {
        use super::super::card_refusal;
        let (two, three) = (site(2), site(3));
        // The card of the real run.
        let q = format!(
            "要合并 #2 和 #3 吗？\n\n- [#2 member birthday]({two})：打印是几月\n- [#3 hours]({three})：只打印不开门的日子\n\n两个都通过了验收，和 main 没有冲突。"
        );
        let given = |answer: &str| {
            let to = |url: &str| card_refusal(&q, answer, Action::Merge, url, None).is_none();
            (to(&two), to(&three))
        };
        for both in [
            "#2 和 #3 都合并",
            "合并 #2 和 #3",
            "Merge #2 and #3",
            "两个都合并",
        ] {
            assert_eq!(given(both), (true, true), "{both}");
        }
        assert_eq!(given("只合并 #2"), (true, false));
        assert_eq!(given("只合并 #3"), (false, true));
        assert_eq!(given("合并 #2，#3 先等等"), (true, false));
        for none in [
            "都先不合并",
            "#2 和 #3 都先别合并",
            "#2 和 #4 都合并",
            "合并 #4",
        ] {
            assert_eq!(given(none), (false, false), "{none}");
        }
        assert_eq!(given("合并 #2，关闭 #3"), (true, false));
        // One number for the PRs of two repositories says neither.
        let same = format!("Merge these 2 PRs? {API} {}", site(7));
        assert!(card_refusal(&same, "Merge #7", Action::Merge, API, None).is_some());
        assert!(card_refusal(&same, "Merge both", Action::Merge, API, None).is_none());
    }
}
