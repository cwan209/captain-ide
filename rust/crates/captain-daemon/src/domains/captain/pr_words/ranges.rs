//! "#3 到 #12" is ten PRs, and "11 个" counts eleven. A person whose work had grown to a dozen PRs
//! ordered them that way, clicked two cards that said so, and was refused three times (real Claude,
//! 12/25).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{all, regex};

/// Chinese and Arabic numbers from two on, up to 99.
pub(super) const TWO_OR_MORE: &str =
    r"[二三四五六七八九]?十[一二三四五六七八九]?|[两俩二三四五六七八九]|[1-9]\d|[2-9]";
/// The same in English words.
pub(super) const TWO_TO_TWELVE: &str = "two|three|four|five|six|seven|eight|nine|ten|eleven|twelve";

/// The number that `word`, one of the above, stands for.
pub(super) fn counted(word: &str) -> Option<usize> {
    if let Ok(n) = word.parse() {
        return Some(n);
    }
    if let Some(at) = TWO_TO_TWELVE.split('|').position(|w| w == word) {
        return Some(at + 2);
    }
    let digit = |s: &str| match s {
        "两" | "俩" => Some(2),
        s => "一二三四五六七八九"
            .chars()
            .position(|c| s == c.to_string())
            .map(|at| at + 1),
    };
    match word.split_once('十') {
        None => digit(word),
        Some((tens, ones)) => {
            let tens = if tens.is_empty() { 1 } else { digit(tens)? };
            let ones = if ones.is_empty() { 0 } else { digit(ones)? };
            Some(tens * 10 + ones)
        }
    }
}

/// `text` with each PR of a range by its own number: the first and the last, and those between that
/// are among `known`. The numbers of a repository's issues lie between those of its PRs.
pub(super) fn in_full(text: &str, known: &BTreeSet<String>) -> String {
    static RANGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)(?:从\s*|\bfrom )?#(\d{1,7})\s*(?:一直)?(?:到|至|[-–—~～]|\b(?:to|through|thru)\b)\s*#?(\d{1,7})\b",
        )
    });
    let Some(range) = all(&RANGE) else {
        return text.to_owned();
    };
    let numbers = known
        .iter()
        .filter_map(|u| u.rsplit('/').next()?.parse().ok());
    let numbers: BTreeSet<u32> = numbers.collect();
    let full = range.replace_all(text, |c: &regex::Captures<'_>| {
        let (Ok(from), Ok(to)) = (c[1].parse::<u32>(), c[2].parse::<u32>()) else {
            return c[0].to_owned();
        };
        if from >= to {
            return c[0].to_owned();
        }
        let mut prs = BTreeSet::from([from, to]);
        prs.extend(numbers.range(from..=to));
        let prs: Vec<String> = prs.iter().map(|n| format!("#{n}")).collect();
        prs.join("、")
    });
    full.into_owned()
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Said, card_refusal, refusal};
    use super::*;

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    #[test]
    fn numbers_in_words_count() {
        for (word, n) in [
            ("2", 2),
            ("11", 11),
            ("两", 2),
            ("九", 9),
            ("十", 10),
            ("十一", 11),
            ("二十", 20),
            ("三十四", 34),
            ("two", 2),
            ("twelve", 12),
        ] {
            assert_eq!(counted(word), Some(n), "{word}");
        }
    }

    /// The PRs #1 to #13 that `words` merge; #9 is not one, and #13 is somebody else's.
    fn merged(words: &str) -> Vec<u32> {
        let prs = || (1..=13).filter(|n| *n != 9);
        let said = Said {
            words,
            open: prs().map(site).collect(),
            own: prs().filter(|n| *n != 13).map(site).collect(),
            ..Said::default()
        };
        let given = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
        prs().filter(given).collect()
    }

    #[test]
    fn a_message_may_order_a_range() {
        let ten = [3, 4, 5, 6, 7, 8, 10, 11, 12];
        let with_one = [&[1], &ten[..]].concat();
        for words in [
            "#1 合了，手册从 #3 到 #12 按顺序都合了吧。",
            "#1 合了，手册从 #3 到 #12 按顺序都合了吧。#2 照你说的先补好手册，补好了告诉我。",
            "#1 和 #3 到 #12 这 10 个都合了吧",
        ] {
            assert_eq!(merged(words), with_one, "{words}");
        }
        for words in [
            "#3-#12 都合了吧",
            "merge all of #3 to #12",
            "#3~12 依次合并",
        ] {
            assert_eq!(merged(words), ten, "{words}");
        }
        for words in [
            "#3 到 #12 先别合",
            "#3 到 #12 都合并成一个",
            "#3 到 #12 合并",
            "#3 到 #12 绿了都合了吧",
            // Not as many: something else is meant.
            "#3 到 #12 这 5 个都合了吧",
            "这 2 个合了吧",
        ] {
            assert_eq!(merged(words), Vec::<u32>::new(), "{words}");
        }
        // The order of the real run, with three PRs named last.
        let three = [site(2), site(3), site(4)].join(" ");
        for words in [
            "三个按你说的顺序都合了吧，有冲突就解掉，解完接着合，不用再问我。",
            "三个都合了吧，有冲突就解掉，不用再问我",
        ] {
            let said = Said {
                words,
                before: vec![&three],
                ..Said::default()
            };
            assert_eq!(refusal(&said, Action::Merge, &site(3), None), None);
        }
        assert_eq!(merged("#4 和 #5 这 2 个都合了吧"), [4, 5]);
    }

    #[test]
    fn one_of_a_range_may_be_left_out() {
        let but_five = [3, 4, 6, 7, 8, 10, 11, 12];
        for words in [
            "#3 到 #12 除了 #5 都合了吧",
            "除了 #5，#3 到 #12 都合了吧",
            "#3 到 #12 都合了吧，#5 除外",
            "#3 到 #12 都合了吧，#5 留着",
            "#3 到 #12 都合了吧，跳过 #5",
            "#3 到 #12 都合了吧。#5 我还要看",
            "#5 有点问题，#3 到 #12 都合了吧",
            "merge all of #3 to #12 except #5",
            "merge all of #3-#12, #5 is broken",
        ] {
            assert_eq!(merged(words), but_five, "{words}");
        }
        assert_eq!(merged("除了 #5 和 #7，#3 到 #8 都合了吧"), [3, 4, 6, 8]);
        assert_eq!(merged("#3 到 #5 都合了吧，#5 没问题"), [3, 4, 5]);
        for words in [
            "#5 之前的都合了吧",
            "除了 #5 都合了吧",
            "change the base of #3 to #5, then merge #3",
        ] {
            assert_eq!(merged(words), Vec::<u32>::new(), "{words}");
        }
    }

    #[test]
    fn a_card_may_ask_for_eleven() {
        let eleven = || (1..=12).filter(|n| *n != 2);
        let list: Vec<String> = eleven().map(site).collect();
        let list = list.join("\n");
        let each: Vec<String> = eleven().map(|n| format!("#{n}")).collect();
        let given = |q: &str, answer: &str| {
            let yes = |n: &u32| card_refusal(q, answer, Action::Merge, &site(*n), None).is_none();
            (1..=12).filter(yes).collect::<Vec<_>>()
        };
        let every: Vec<u32> = eleven().collect();
        // The two cards of the real run.
        let ranged = format!(
            "现在按顺序合并 #1 和 #3 到 #12 这 11 个 PR 吗？#1 现在还开着。先合 #1 会员列表筛选，再按编号合十份手册；#2 不在里面。\n{list}"
        );
        let named = format!("合并 {} 这 11 个 PR 吗？\n{list}", each.join("、"));
        let counted = format!("合并这十一个 PR 吗？\n{list}");
        for q in [&ranged, &named, &counted] {
            for yes in ["合并 #1 和 #3 到 #12", "11 个都合并", "合并", "都合并"] {
                assert_eq!(given(q, yes), every, "{q} {yes}");
            }
            assert_eq!(given(q, "只合并 #3 到 #12"), every[1..], "{q}");
            for no in ["先都不合", "10 个都合并", "合并 #1 到 #13"] {
                assert_eq!(given(q, no), Vec::<u32>::new(), "{q} {no}");
            }
        }
        // It says ten and lists eleven.
        let wrong = named.replace("11 个", "10 个");
        assert_eq!(given(&wrong, "合并"), Vec::<u32>::new());
    }
}
