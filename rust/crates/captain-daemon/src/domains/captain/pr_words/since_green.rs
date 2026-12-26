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

/// Takes it back without a word about merging: the PR is given up or done over, main is closed, or it
/// waits for another PR. The commands of the page they build ("取消按钮", "冻结表头") are no such thing.
static GIVES_UP: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)把\s*(?:它|[这那]个\s*(?:pr)?)\s*(?:先|给)*关|[这那]个\s*pr\s*(?:先|就|也)*\s*(?:不要|不用|作废|关|放)|(?:它|[这那]个\s*pr)\s*的?(?:做法|思路|方向|改法)?(?:不对|有问题)|(?:它|[这那]个\s*pr).{0,12}(?:重写|重做|重来)|",
        r"(?:取消|撤回|撤销|收回|作废)\s*(?:刚才|刚刚|之前|前面|上面|上一)(?:那|说|讲|的?[吧。！!\s]*$)|(?:刚才|刚刚|之前)(?:说|讲)的.{0,6}(?:取消|作废|不算|撤回|收回)|",
        r"(?:main|master|主分支|主干)\s*(?:先|上|现在|已经|都|被|又|给)*\s*(?:冻结|锁|弄?坏|挂|红)|(?:冻结|锁住?|弄坏了?)\s*(?:main|master|主分支|主干)|什么都(?:先)?(?:别|不要)动|^\s*(?:下?周[一二三四五六日末天]?|明天|后天|过几天|改天)\s*再(?:说|弄[吧。！!\s]*$)|",
        r"\b(?:scrap|drop|close|abandon|cancel) (?:it|(?:that|this)(?: (?:pr|one))?)\s*(?:[.,!]|$)|\b(?:freeze|lock) (?:main|master)\b|\b(?:main|master) is (?:frozen|locked|broken|red)\b|\bnothing (?:goes|gets|lands) (?:in|into|on) (?:main|master)\b",
    ))
});
/// Waits for a PR that it names.
static WAITS_FOR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)等\s*(?:[\w.-]+/[\w.-]+)?#\d+\s*(?:先)?(?:合|进|上|过|好|完)?(?:并|去|线|了|完)*(?:之后|以后|后)?\s*(?:再(?:说|弄|看|动|合|进|来)|[吧。！!，,\s]*$)|#\d+\s*(?:得|要|必须|应该)?先进|",
        r"\bwait(?:s|ing)? (?:for|until|on) (?:[\w.-]+/[\w.-]+)?#\d+",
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
        return holds_up(later) || matches(&GIVES_UP, &own);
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
    !is_only_of_others(later, url)
        && (next && matches(&OF_THIS_ONE, &own)
            || beyond()
            || matches(&GIVES_UP, &own)
            || matches(&WAITS_FOR, &own))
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
            "取消按钮改成灰色",
            "把表头冻结",
            "把弹窗关掉的动画去掉",
            "把这个按钮关掉以后的提示改一下",
            "#3 等 Selma 看过再合",
            "#3 的说明再写清楚一点",
            "Close the menu when I click outside",
            "drop this column",
            "它的颜色不对",
            "取消刚才的弹窗动画",
            "这个 PR 模板有问题，改一下",
            "等 #3 合了，再给首页加个搜索框",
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
            "把它关了吧",
            "那个 PR 不要了",
            "取消刚才那个",
            "撤回刚才说的",
            "周一再说",
            "main 先冻结",
            "#3 把 main 弄坏了，什么都别动",
            "等 #3 合了再说",
            "等 #3 先进去",
            "它要等 #3",
            "#3 要先进去",
            "scrap that PR",
            "freeze main until Monday",
            "nothing goes into main today",
            "wait for #3",
        ] {
            assert!(undoes_green(words, URL, true), "{words}");
        }
    }
}
