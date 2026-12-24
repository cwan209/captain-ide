//! "那三个按顺序都合了吧", "merge both": one order for all of the PRs spoken of, without a number.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Action, BARE, URL, all, matches, regex, without};

/// How many PRs an order is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HowMany {
    /// "those three".
    Count(usize),
    /// "all of them".
    All,
}

/// "those three", "那三个 PR": the number stands in the first or the second group.
static COUNTED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:all |both )?(?:of )?(?:the |these |those )?(two|three|four|five|six|[2-9])(?: of them)?(?: prs| pull requests)?\b(?:\s*都)?|",
        r"[那这]?\s*([两俩二三四五六2-9])\s*个\s*(?:prs?|pull requests?)?",
    ))
});
/// "both" also counts.
static BOTH: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\bboth(?: of them| prs| pull requests)?\b|[那这]?俩"));
static ALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:all of them|them all|all (?:the |these |those )?(?:prs|pull requests)|them|all)\b|全部|全都|都",
    )
});
/// How the several are to be done; nothing about whether or when.
static ORDERLY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:in (?:that |this )?order|one by one|one after (?:the other|another))\b|按照?顺序|依次|挨个|逐个|一个个|一起|都",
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
        let word = c.get(1).or_else(|| c.get(2))?.as_str().to_lowercase();
        Some(match word.as_str() {
            "two" | "两" | "俩" | "二" => 2,
            "three" | "三" => 3,
            "four" | "四" => 4,
            "five" | "五" => 5,
            "six" | "六" => 6,
            digit => digit.parse().ok()?,
        })
    };
    let mut found = None;
    let mut left = words.to_owned();
    for (re, how) in [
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
            Some(how) => how,
            None => HowMany::Count(count(&hit)?),
        });
        left = re.replace(&left, " # ").into_owned();
        break;
    }
    let left = without(&ORDERLY, &left);
    let both = Action::Merge.asked_for(&left) && Action::Close.asked_for(&left);
    // A number that is left names a PR; a second "both" or "all" may be about others.
    let more = [&BARE, &ONE, &COUNTED, &BOTH, &ALL];
    if both || more.iter().any(|re| matches(re, &left)) {
        return None;
    }
    found.map(|how| (left, how))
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
    for prs in chat.filter(|prs| !prs.is_empty()) {
        met.extend(prs);
        let enough = match how {
            HowMany::Count(n) => met.len() >= n,
            HowMany::All => true,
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
        // Others' PRs do not count when they name the repository.
        let words = "site 那三个都合了吧";
        assert!(ok(words, &[&three, API], Action::Merge, None));
    }

    #[test]
    fn what_is_open_in_the_repository_may_settle_it() {
        let yes = |words: &str, before: &[&str], open: &[u32]| {
            let said = Said {
                words,
                before: before.to_vec(),
                open: open.iter().map(|n| site(*n)).collect(),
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
}
