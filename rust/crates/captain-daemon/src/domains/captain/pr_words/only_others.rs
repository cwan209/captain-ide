//! A message about other PRs, sent right after an order for this one.

use std::sync::LazyLock;

use regex::Regex;

use super::both::numbers;
use super::{NOT, PRAISE, matches, own_lines, regex, without};

/// "The others", "all", or a wait: a message with one of them is not only about the PRs it names.
static BEYOND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)其[他它余]|剩|都|全|所有|每|再|后|只|改成|换成|",
        r"\b(?:others?|rest|all|both|every(?:thing)?|any|first|before|after|then|until|only|just|instead)\b",
    ))
});

/// Whether every sentence that the person typed names PRs, the one at `url` is none of them, and
/// nothing in it holds anything up. "#3 绿了就合，#4 一样", sent as "Merge #2" was clicked, undid
/// that click (real Claude, 12/26).
#[must_use]
pub fn is_only_of_others(words: &str, url: &str) -> bool {
    let own = own_lines(words);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let mut sentences = own
        .split(['。', '！', '!', '？', '?', '；', ';', '\n'])
        .flat_map(|s| s.split(". "))
        .filter(|s| !s.trim().is_empty())
        .peekable();
    sentences.peek().is_some()
        && sentences.all(|s| {
            let named = numbers(s);
            !named.is_empty() && !named.contains(ours)
        })
        && !matches(&NOT, &without(&PRAISE, &own))
        && !matches(&BEYOND, &own)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ] {
            assert!(!of_others(words), "{words}");
        }
    }
}
