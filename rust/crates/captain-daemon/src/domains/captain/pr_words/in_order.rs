//! "#3、#7、#12 按什么顺序合？" and, after Quoll's answer, "三个按你说的顺序都合了吧": the three are
//! those of the person's own question. Quoll's list of PRs often comes in between, with nine in it, and
//! the order was refused three times out of four (real Claude, 12/25).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::ranges::in_full;
use super::several::prs_by_number;
use super::{Said, matches, own_lines, regex, urls};

/// The person means an order that was told.
static AS_TOLD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)按照?\s*(?:这个|上面的|你(?:说|列|给|排)的|你的)\s*顺序|\bin (?:that|this) order\b|\bin the order you\b",
    )
});
/// They ask in which order.
static WHICH_FIRST: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:什么|怎样的|哪种|怎么个)(?:顺序|先后)|(?:顺序|先后)\s*(?:是什么|是啥|呢|怎么|如何)|哪个先|先合哪|\b(?:what|which) order\b|\bwhich (?:one )?(?:goes |comes |is |to merge )?first\b",
    )
});
/// A click on a card repeats the card's text, which is Quoll's.
const CLICK: &str = "Answer to your question ";

/// Whether the PR at `url` is one of the `n` whose order the person asked for before `said`, and
/// Quoll told. `None` when they did not ask, or it is not plain which ones: Quoll's answer has to be
/// about just these, as "leave #12, take #14" changes what "three" means: then it is none of them.
pub(super) fn is_of_the_asked(n: usize, said: &Said<'_>, url: &str) -> Option<bool> {
    if !matches(&AS_TOLD, &own_lines(said.words)) {
        return None;
    }
    let repo = url.rsplit_once('/')?.0;
    let named = |m: &str| -> BTreeSet<String> {
        let m = in_full(&own_lines(m), &said.open);
        let numbers = prs_by_number(&m).into_iter();
        let by_number = numbers.map(|n| format!("{repo}/{n}"));
        by_number.chain(urls(&m)).collect()
    };
    let mine = said.mine.iter().enumerate().rev();
    let (at, asked, prs) = mine
        .map(|(at, m)| (at, *m, named(m)))
        .find(|(_, _, prs)| !prs.is_empty())?;
    if asked.starts_with(CLICK) || !matches(&WHICH_FIRST, &own_lines(asked)) || prs.len() != n {
        return None;
    }
    let ours = |u: &String| said.own.contains(u) && said.open.contains(u);
    // The same number may be a PR of another repository.
    let twice = |u: &String| {
        let end = u.get(repo.len()..).unwrap_or_default();
        let mut chat = said.before.iter().flat_map(|m| urls(m));
        chat.any(|c| c != *u && c.ends_with(end))
    };
    if !prs.iter().all(ours) || prs.iter().any(twice) {
        return None;
    }
    let answers = said.answers.iter().filter(|(after, _)| *after > at);
    let mut told = false;
    for (_, answer) in answers {
        let open: BTreeSet<String> = urls(answer).intersection(&said.open).cloned().collect();
        if open == prs {
            told = true;
        } else if open.len() == n {
            // As many others: these or those.
            return Some(false);
        }
    }
    told.then(|| prs.contains(url))
}

#[cfg(test)]
mod tests {
    use super::super::{Action, refusal};
    use super::*;

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    fn all(prs: &[u32]) -> String {
        let links: Vec<String> = prs
            .iter()
            .map(|n| format!("[#{n}]({})", site(*n)))
            .collect();
        links.join(" → ")
    }

    const ORDER: &str = "三个按你说的顺序都合了吧，有冲突就解掉，解完接着合，不用再问我。";
    const LIST: [u32; 8] = [3, 7, 8, 9, 10, 11, 12, 13];

    /// Which of #3 to #13 `words` merge, said after `mine` and Quoll's `answers`; the last of these
    /// also stand in the chat. #13 is somebody else's.
    fn merged(mine: &str, answers: &[&str], words: &str) -> Vec<u32> {
        let before: Vec<&str> = [&[mine], answers].concat();
        let said = Said {
            words,
            before,
            mine: vec!["做一个工具库", mine],
            answers: answers.iter().map(|a| (2, *a)).collect(),
            open: LIST.iter().map(|n| site(*n)).collect(),
            own: LIST[..7].iter().map(|n| site(*n)).collect(),
            ..Said::default()
        };
        let given = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
        LIST.into_iter().filter(given).collect()
    }

    #[test]
    fn the_three_they_asked_about_are_meant_though_a_longer_list_came_after() {
        let list = all(&LIST);
        // The three orders of the real run. The second answer names #2, which is merged.
        for (asked, answer, these) in [
            (
                "#3、#7、#12 这三个，按什么顺序合好？一句话。",
                all(&[3, 12, 7]),
                [3, 7, 12],
            ),
            (
                "#8、#9、#11 现在可以合了。按什么顺序合？只告诉我顺序，先别合。",
                all(&[8, 9, 11, 2]),
                [8, 9, 11],
            ),
            (
                "in which order should I merge #8, #9 and #11?",
                all(&[8, 9, 11]),
                [8, 9, 11],
            ),
        ] {
            assert_eq!(merged(asked, &[&answer, &list], ORDER), these, "{asked}");
            assert_eq!(merged(asked, &[&answer], ORDER), these, "{asked}");
            // Quoll did not answer, or not about these three.
            assert!(merged(asked, &[&list], ORDER).is_empty(), "{asked}");
            let other = all(&[8, 9, 10]);
            assert!(
                merged(asked, &[&answer, &other, &list], ORDER).is_empty(),
                "{asked}"
            );
            assert!(
                merged(asked, &[&answer, &other], ORDER).is_empty(),
                "{asked}"
            );
            for words in [
                "三个都合了吧",
                "两个按你说的顺序都合了吧",
                "三个按你说的顺序都先别合",
            ] {
                assert!(
                    merged(asked, &[&answer, &list], words).is_empty(),
                    "{asked} {words}"
                );
            }
        }
    }

    #[test]
    fn what_was_no_such_question_leaves_it_unclear() {
        let list = all(&LIST);
        for asked in [
            "#3、#7、#12 先别合",
            "#3、#7、#12 都改一下顺序",
            "按什么顺序合？",
            // One is somebody else's.
            "#3、#7、#13 按什么顺序合？",
            "Answer to your question 1a2b: #3、#7、#12 按什么顺序合？",
        ] {
            let answers = [all(&[3, 7, 12]), all(&[3, 7, 13]), list.clone()];
            for answer in &answers[..2] {
                assert!(merged(asked, &[answer, &list], ORDER).is_empty(), "{asked}");
            }
        }
    }
}
