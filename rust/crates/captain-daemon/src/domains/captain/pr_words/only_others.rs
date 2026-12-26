//! A message about other PRs, sent right after an order for this one.

use std::sync::LazyLock;

use regex::Regex;

use super::both::numbers;
use super::{
    Action, NOT, PRAISE, is_plain, matches, once_passed, own_lines, regex, takes_back, without,
};

/// "The others", "all", or a wait: a message with one of them is not only about the PRs it names.
static BEYOND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)其[他它余]|剩|都|全|所有|每|再|后|只|改成|换成|",
        r"\b(?:others?|rest|all|both|every(?:thing)?|any|first|before|after|then|until|only|just|instead)\b",
    ))
});

/// "#3 的标题改短一点", "#4 检查过了吗": a wish or a question about what belongs to another PR.
static OF_IT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:把\s*)?(?:[\w.-]+/[\w.-]+)?#\d+\s*的?\s*(?:标题|描述|说明|检查|测试|ci)",
        r"(?:改(?:一下|[短长]一?点)吧?|(?:都|全)?(?:通过|过|绿)了吗)\s*$",
    ))
});

/// Whether `later`, said after the order to do `action` on the PR at `url`, takes that order back or
/// holds it up.
#[must_use]
pub fn undoes(later: &str, action: Action, url: &str) -> bool {
    is_other_number(later, url) || takes_back(later, action) && !is_only_of_others(later, url)
}

/// Whether every sentence that the person typed names PRs, the one at `url` is none of them, and
/// each is an order to merge those or asks for something of theirs: "#3 绿了就合，#4 一样", sent as
/// "Merge #2" was clicked, undid that click (real Claude, 12/26). Nothing else will do: "打错了，是
/// #3" names only the other one too, and means that this one must not be merged.
fn is_only_of_others(words: &str, url: &str) -> bool {
    let own = own_lines(words);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let sentences: Vec<&str> = own
        .split(['。', '！', '!', '？', '?', '；', ';', '\n'])
        .flat_map(|s| s.split(". "))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let is_order = |s: &str| {
        let order = once_passed(s).unwrap_or_else(|| s.to_owned());
        order
            .split(['。', '\n'])
            .filter(|o| !o.trim().is_empty())
            .all(|o| Action::Merge.asked_for(o) && is_plain(o, Action::Merge))
    };
    !sentences.is_empty()
        && sentences.iter().all(|s| {
            let named = numbers(s);
            !named.is_empty() && !named.contains(ours) && (matches(&OF_IT, s) || is_order(s))
        })
        && !matches(&NOT, &without(&PRAISE, &own))
        && !matches(&BEYOND, &own)
}

/// "#3!", sent alone after an order for the PR at `url`: the number was wrong.
fn is_other_number(words: &str, url: &str) -> bool {
    static NUMBER_ONLY: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"^[\s*]*(?:[\w.-]+/[\w.-]+)?#\d+[\s*!！。.]*$"));
    let own = own_lines(words);
    let ours = url.rsplit('/').next().unwrap_or_default();
    matches(&NUMBER_ONLY, &own) && !numbers(&own).contains(ours)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_alone_corrects_the_one_before() {
        let url = "https://github.com/acme/app/pull/2";
        for (words, other) in [("#3", true), ("*#3", true), ("#3！", true), ("#2", false)] {
            assert_eq!(is_other_number(words, url), other, "{words}");
        }
        assert!(!is_other_number("合并 #3", url));
    }

    #[test]
    fn words_about_other_prs_only() {
        let of_others =
            |words: &str| is_only_of_others(words, "https://github.com/acme/app/pull/2");
        for words in [
            "#3 绿了就合，#4 一样",
            "#3 没问题，合吧",
            "合并 https://github.com/acme/app/pull/3",
            "#3 的标题改短一点。#4 检查过了吗？",
            "merge #3",
        ] {
            assert!(of_others(words), "{words}");
        }
        for words in [
            "",
            "等一下",
            "#2 和 #3 一起合",
            "先合 #3",
            "#3 合了，其他的放着",
            "#3 合了再说",
            "只合 #3，别的不动",
            "#3 绿了就合。这个改一下标题",
            "merge #3 first",
            "merge #3 and leave the rest",
            "只合 #3",
            "改成合 #3",
            // The wrong number, or what this one has to do with the other.
            "打错了，是 #3",
            "是 #3",
            "#3!",
            "我说的是 #3",
            "搞错了，合 #3",
            "换 #3 吧",
            "sorry, I meant #3",
            "oops, wrong one, merge #3",
            "这个依赖 #3",
            "#3 替代了它",
            "合到 #3 里",
            "跟 #3 一起合",
            "it breaks #3",
        ] {
            assert!(!of_others(words), "{words}");
        }
    }
}
