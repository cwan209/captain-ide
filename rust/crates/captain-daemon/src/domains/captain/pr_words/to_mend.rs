//! "#41 还要改", said before "都合了吧": what the person wants changed in a PR before it is merged. The
//! words alone cannot say whether that was done since; `service/pr_mended.rs` looks at the PR.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::own::numbered;
use super::ranges::in_full;
use super::several::prs_by_number;
use super::{Said, URL, matches, own_lines, regex, urls, without};

static WISH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)改|修|有(?:点|个|些|一些)?小?问题|有\s*bug|坏了|不对|没做完|还没好|",
        r"\b(?:needs? (?:more |some |a )?(?:work|changes?|fix|fixing)|broken|please (?:fix|change)|has (?:a |some )?(?:bugs?|problems?|issues?))\b",
    ))
});

/// A question, what is done already, a condition, a conflict (`solve.rs`), and what is changed on
/// GitHub without a commit.
static NO_WISH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[?？]|吗|什么|哪|怎么|的话|如果|有问题(?:就|再|找|跟|告诉)|冲突|标题|描述|",
        r"(?:改|修)(?:好|完|过|了|得|动)|已经?(?:改|修)|刚(?:改|修)|",
        r"\b(?:if|conflicts?|title|description|fixed|changed)\b",
    ))
});

/// What takes such a wish back, or says that it was met.
static FINE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:不用|不必|不需要|先别|别|不要|没必要)再?(?:改|修)|不(?:改|修)了|算了|没有?(?:什么)?问题|没毛病|可以了|",
        r"(?:改|修)(?:好|完)了|(?:改|修)得(?:很|挺)?(?:好|不错)|现在好了|",
        r"\b(?:no (?:changes?|problems?|issues?)|as (?:it )?is|(?:looks|is) (?:good|fine|ok|okay)(?: now)?|never mind)\b",
    ))
});

/// Of what they say about the PR at `url` in `message`: whether they want it changed first. None when
/// they say nothing of the kind.
fn wants(message: &str, said: &Said<'_>, url: &str) -> Option<bool> {
    let number = url.rsplit('/').next().unwrap_or_default();
    let this = BTreeSet::from([url.to_owned()]);
    let mut own = own_lines(message);
    // "#41 Fix the header" is what the PR is called.
    for title in said.titles.values().flat_map(|t| t.lines()) {
        if !title.trim().is_empty() {
            own = own.replace(title.trim(), " ");
        }
    }
    let own = in_full(&numbered(&own, said), &this);
    let mut found = None;
    for sentence in own.split(['.', '。', ';', '；', '!', '！', '\n']) {
        // "#41 可以，按钮还要改" goes on about #41.
        let mut about = false;
        for part in sentence.split([',', '，']) {
            let (prs, numbers) = (urls(part), prs_by_number(&without(&URL, part)));
            if !prs.is_empty() || !numbers.is_empty() {
                about = prs.contains(url) || numbers.contains(number);
            }
            if !about {
                continue;
            }
            if matches(&FINE, part) {
                found = Some(false);
            } else if matches(&WISH, part) && !matches(&NO_WISH, part) {
                found = Some(true);
            }
        }
    }
    found
}

/// Which of their earlier messages (`said.mine`) asks for a change in the PR at `url` that is still to
/// come as far as their words tell. None when the order itself names the PR: then they mean it as it is.
#[must_use]
pub fn to_mend(said: &Said<'_>, url: &str) -> Option<usize> {
    let number = url.rsplit('/').next().unwrap_or_default();
    let order = own_lines(said.words);
    if urls(&order).contains(url) || prs_by_number(&numbered(&order, said)).contains(number) {
        return None;
    }
    let mut newest = said.mine.iter().enumerate().rev();
    let (at, wanted) = newest.find_map(|(i, m)| Some((i, wants(m, said, url)?)))?;
    wanted.then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL_41: &str = "https://github.com/acme/app/pull/41";

    fn found(mine: &[&str], words: &str) -> Option<usize> {
        let said = Said {
            words,
            mine: mine.to_vec(),
            open: [URL_41.to_owned()].into(),
            titles: [(URL_41.to_owned(), "Fix opening hours".to_owned())].into(),
            ..Said::default()
        };
        to_mend(&said, URL_41)
    }

    #[test]
    fn a_change_they_want_first() {
        for m in [
            "#41 还要改",
            "#41 有问题，按钮点不动",
            "#41 可以，按钮还要改",
            "#42 看过了，#41 要改一下",
            "把 #41 的按钮改大一点",
            "#41 needs work",
            "PR 41 has a bug",
            "opening hours 那个 PR 还要改",
        ] {
            assert_eq!(found(&[m], "都合了吧"), Some(0), "{m}");
        }
    }

    #[test]
    fn what_asks_for_no_change() {
        for m in [
            "#41 改了什么？",
            "#41 有问题吗",
            "#41 有问题就告诉我",
            "#41 没问题",
            "#41 改得不错",
            "#41 有冲突就修一下冲突",
            "#41 标题改短一点",
            "#41 看过了，#42 还要改",
            "#42 还要改",
            "按钮还要改",
            "#41 Fix opening hours",
            "Is #41 broken?",
        ] {
            assert_eq!(found(&[m], "都合了吧"), None, "{m}");
        }
    }

    #[test]
    fn their_newest_word_about_it_counts() {
        assert_eq!(found(&["#41 还要改", "#41 不用改了"], "都合了吧"), None);
        assert_eq!(found(&["#41 没问题", "#41 还要改"], "都合了吧"), Some(1));
        assert_eq!(found(&["#41 还要改", "#41 到哪了？"], "都合了吧"), Some(0));
        assert_eq!(found(&["#41 还要改"], "#41 合了吧"), None);
        assert_eq!(found(&["#41 还要改"], "opening hours 那个合了吧"), None);
    }
}
