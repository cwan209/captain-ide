//! What the person writes between "#2 绿了就合" and the moment the checks have passed. That takes many
//! minutes, and they talk about other things meanwhile: four of five such orders were gone by then,
//! and a card asked for each again (real Claude, 12/26).

use std::sync::LazyLock;

use regex::Regex;

use super::both::numbers;
use super::only_others::{is_only_of_others, is_other_number};
use super::{
    Action, holds_up, matches, once_passed, own_lines, regex, speaks_of_merging, takes_back,
};

/// How the PR stands: asking that takes nothing back.
static ASKS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:[\w.-]+/[\w.-]+)?#\d+\s*的?\s*(?:现在)?\s*(?:ci|检查|测试)?\s*(?:现在)?(?:怎么样|如何|",
        r"(?:都|全)?(?:通过|过|绿|跑完|合|合并|好)了(?:吗|没有?))了?\s*[?？]?\s*$|",
        r"^\s*(?:is|are)\s+(?:the checks of\s+)?#\d+\s+(?:merged|green|in|done|passed)(?:\s+yet)?\s*\?\s*$",
    ))
});
/// Names only another PR, right after the order: the number was wrong, or the two belong together.
static OF_THIS_ONE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)错|不对|换\s*(?:成\s*)?#|改[成为]?合|改[成为]\s*#|替代|取代|依赖|[跟和与]\s*#\d+.*冲突|我(?:说|指)的是|",
        r"\b(?:meant|mean|wrong|oops|sorry|instead|replaces?|depends?|conflicts?|breaks?)\b",
    ))
});
/// With a word about merging: it may be about more than the PRs it names.
static BEYOND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)其[他她它余]|别的|剩|都|全|所有|每|一起|先|只|再合|",
        r"\b(?:first|before|only|just|others?|rest|all|both|every(?:thing)?|any(?:thing)?|them)\b",
    ))
});

/// Whether `later` takes the order back, or may do so, that the person gave for the PR at `url` for
/// when its checks have passed. `next`: it is the first they wrote after that.
#[must_use]
pub fn undoes_green(later: &str, url: &str, next: bool) -> bool {
    let own = own_lines(later);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let named = numbers(&own);
    if named.is_empty() {
        return holds_up(later);
    }
    if named.contains(ours) {
        let order = once_passed(later);
        return !matches(&ASKS, &own)
            && takes_back(order.as_deref().unwrap_or(later), Action::Merge)
            && !is_only_of_others(later, url);
    }
    if is_other_number(later, url) {
        return next;
    }
    let beyond = || {
        matches(&BEYOND, &own) && (own.contains('合') || speaks_of_merging(&own) || holds_up(later))
    };
    !is_only_of_others(later, url) && (next && matches(&OF_THIS_ONE, &own) || beyond())
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/app/pull/2";

    #[test]
    fn talk_about_other_things_leaves_it() {
        for words in [
            "再给首页加一个搜索框",
            "页脚的颜色太浅了，改深一点",
            "谢谢",
            "#3 的标题改短一点",
            "#3 为什么要动配置文件？",
            "#3 等 Selma 点头再合",
            "#3 绿了就合",
            "合并 #3",
            "#2 绿了就合",
            "#2 绿了吗？",
            "#2 现在怎么样了？",
            "合并 #2",
            "Is #2 merged yet?",
            "Add a search box to the start page",
        ] {
            assert!(!undoes_green(words, URL, true), "{words}");
        }
        // The two that undid "#4 绿了就合" that morning, and what else is about another PR.
        for words in [
            "你说得对。改掉那个写死的数字，再补个测试，都加到 #1 里",
            "把按钮改成红色，加到 #3 里",
            "#3 里这个按钮太小了",
            "解决 #3 的冲突",
        ] {
            assert!(!undoes_green(words, URL, true), "{words}");
        }
        for words in ["打错了，是 #7", "#3"] {
            assert!(!undoes_green(words, URL, false), "{words}");
        }
    }

    #[test]
    fn what_may_be_about_it_undoes_it() {
        for words in [
            "先别合",
            "等一下，都先别合",
            "#2 先别合",
            "#2 我还要补一行",
            "#2 绿了告诉我",
            "#2 等 Selma 点头再合",
            "#2 和 #3 先放着",
            "打错了，是 #3",
            "我说的是 #3",
            "#3",
            "改成合 #3",
            "先合 #3",
            "只合 #3，别的不动",
            "#3 替代了它",
            "这个依赖 #3",
            "它和 #3 冲突",
            "#3 先别合，其他的也是",
            "sorry, I meant #3",
            "merge #3 first",
            "don't merge #2 yet",
            "don't merge anything yet",
        ] {
            assert!(undoes_green(words, URL, true), "{words}");
        }
    }
}
