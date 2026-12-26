//! "合并 #3", then "打错了，是 #7": the same order for another PR. It held #3 up, but was no order for
//! #7, and a card asked for it (real Claude, 12/26).

use std::sync::LazyLock;

use regex::Regex;

use super::{
    Action, NUMBER, URL, all, is_plain, once_passed, own_lines, regex, replaced, without_solving,
};

/// Nothing but the right number: one more word and it is not certain what they want.
static RIGHT_ONE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^(?:(?:哦|啊|呃|哎呀?|不对|不是|抱歉|不好意思|oops|sorry|no|wait)[\s，,。.!！]*)*",
        r"(?:(?:我?(?:刚才|刚刚)?(?:打|写|说|搞|弄|看)?错了|(?:号|编号|数字)(?:打|写)?错了|typo|wrong (?:one|number|pr))[\s，,。.!！:：]*)?",
        r"(?:(?:我(?:说|指|要合)的)?(?:应该)?是|(?:i )?mean[t]?|(?:it['’]s|it is|should be))?\s*",
        r"((?:[\w.-]+/[\w.-]+)?#\d+)[\s吧。.!！]*$",
    ))
});

/// "#37 绿了就合", then "#38 也一样" on its own: it was no order, and a card asked (real Claude, 12/26).
static SAME_TOO: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^(?:还有|然后|对了)?[\s，,]*((?:[\w.-]+/[\w.-]+)?#\d+)\s*(?:(?:也|都)?(?:是)?(?:一样|同样|同理|照办|这样)(?:处理)?|也是)[\s吧。.!！]*$|",
        r"^(?:(?:and|also)\s+)?((?:[\w.-]+/[\w.-]+)?#\d+)[\s,]*(?:too|as well|likewise|the same|same)[\s.!]*$",
    ))
});

/// Whether `words` give another PR what the message before gave one.
#[must_use]
pub fn is_same_too(words: &str) -> bool {
    all(&SAME_TOO).is_some_and(|re| re.is_match(own_lines(words).trim()))
}

/// `later`, the person's next message after `order`, as the order it corrects or repeats for another PR; `None` when it is
/// no such thing.
#[must_use]
pub fn corrected(order: &str, later: &str) -> Option<String> {
    let own = own_lines(order);
    let later = later.trim();
    let right = (all(&RIGHT_ONE)?.captures(later))
        .or_else(|| all(&SAME_TOO)?.captures(later))?
        .iter()
        .skip(1)
        .flatten()
        .next()?
        .as_str();
    let named: Vec<&str> = [&URL, &NUMBER]
        .into_iter()
        .filter_map(|re| all(re))
        .flat_map(|re| re.find_iter(&own).map(|m| m.as_str()))
        .collect();
    let [wrong] = named[..] else {
        return None;
    };
    let plain = once_passed(&own).unwrap_or_else(|| own.clone());
    let plain = without_solving(&plain, Action::Merge);
    let is_order = Action::Merge.asked_for(&plain) && is_plain(&plain, Action::Merge);
    // "PR 3" and "#3" are both the whole name.
    let re = if wrong.starts_with("https") {
        &URL
    } else {
        &NUMBER
    };
    (is_order && wrong != right).then(|| replaced(re, &own, &format!(" {right} ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_is_for_the_pr_they_name_then() {
        for (order, later) in [
            ("合并 #3", "打错了，是 #7"),
            ("合并 #3", "不对，是 #7"),
            ("#3 合了吧", "#7!"),
            ("把 #3 合了", "我说的是 #7"),
            ("merge #3", "sorry, I meant #7"),
            ("merge PR 3", "oops, wrong one, #7"),
            (
                "合并 https://github.com/acme/app/pull/3",
                "写错了，应该是 #7",
            ),
            ("#3 绿了就合", "打错了，是 #7"),
            ("#3 绿了就合", "#7 也一样"),
            ("#3 合了吧，有冲突你解决", "#7 也是一样。"),
            ("merge #3", "#7 too"),
            ("#3 绿了就合", "#7 也是"),
        ] {
            let now = corrected(order, later);
            let now = now.unwrap_or_else(|| panic!("{order} / {later}"));
            assert!(now.contains("#7") && !now.contains('3'), "{now}");
        }
        assert!(once_passed(&corrected("#3 绿了就合", "打错了，是 #7").unwrap()).is_some());
    }

    #[test]
    fn anything_else_is_no_order() {
        for (order, later) in [
            ("#3 是做什么的？", "打错了，是 #7"),
            ("合并 #3 和 #4", "打错了，是 #7"),
            ("先别合 #3", "打错了，是 #7"),
            ("合并 #3", "打错了，是 #7 吗？"),
            ("合并 #3", "打错了，是 #7，先别合"),
            ("合并 #3", "#7 呢？"),
            ("合并 #3", "看看 #7"),
            ("合并 #3", "这个依赖 #7"),
            ("合并 #3", "不是 #7，是 #8"),
            ("合并 #3", "打错了"),
            ("合并 #3", "#3"),
            ("谢谢", "#7"),
            ("谢谢", "#7 也一样"),
            ("#3 先别合", "#7 也一样"),
            ("合并 #3", "#7 也一样，但是等 Rosa"),
            ("合并 #3", "#7 也一样吗？"),
            ("合并 #3", "#7 也是红的"),
        ] {
            assert_eq!(corrected(order, later), None, "{order} / {later}");
        }
    }
}
