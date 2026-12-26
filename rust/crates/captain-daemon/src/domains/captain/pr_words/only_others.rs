//! A message about other PRs, sent right after an order for this one.

use std::sync::LazyLock;

use regex::Regex;

use super::both::numbers;
use super::corrected::is_same_too;
use super::{
    Action, NOT, PRAISE, all, is_plain, matches, once_passed, own_lines, regex, takes_back, without,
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

/// "现在还有哪些 PR 没合？", "#18、#19 检查都过了吗？": a question how things stand takes nothing back. The
/// first undid a click on "合并 #17" (real Claude, 12/26).
static HOW_IT_STANDS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:(?:那|现在|目前|还|我|有|剩)\s*)*(?:哪些|哪几个|几个|多少个?|什么)\s*(?:prs?|pull requests?)?\s*(?:是|还)?\s*",
        r"(?:(?:没|没有|未)\s*合(?:并|进去)?|开着|没关|等我看?|(?:可以|能)\s*合(?:并)?)(?:的|了|呢|吗)*\s*$|",
        r"^\s*(?:(?:[\w.-]+/[\w.-]+)?#\d+\s*(?:[、,，和与跟&]\s*)*)+的?\s*(?:现在)?\s*(?:ci|检查|测试)?\s*(?:现在)?(?:怎么样|如何|",
        r"(?:都|全)?(?:通过|过|绿|跑完|合|合并|好)了(?:吗|没有?))了?\s*$|",
        r"^\s*(?:which|what)\s+(?:prs?|pull requests?)\s+(?:is|are)\s+(?:still\s+|now\s+)*(?:open|left|unmerged|not merged(?: yet)?)\s*$|",
        r"^\s*(?:is|are)\s+(?:the checks of\s+)?#\d+(?:(?:\s*,|\s+and)\s*#\d+)*\s+(?:merged|green|in|done|passed)(?:\s+yet)?\s*$",
    ))
});

/// Whether all that the person typed is such questions, or where their PRs are.
pub(super) fn only_asks(words: &str) -> bool {
    if tells_where(words) {
        return true;
    }
    let own = own_lines(words);
    let mut sentences = own
        .split(['。', '！', '!', '？', '?', '；', ';', '\n'])
        .filter(|s| !s.trim().is_empty())
        .peekable();
    sentences.peek().is_some() && sentences.all(|s| matches(&HOW_IT_STANDS, s))
}

/// "给我一张卡片，我一起点", "one card for both, please": how they want to be asked, not what about. The 一起 in
/// it undid two clicks on other PRs (real Claude, 12/26).
static ASK_ON_A_CARD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[，,]\s*(?:请|麻烦|你)*(?:给我|发我|出|开|做|弄)\s*(?:一?张|个)\s*(?:卡片|卡)(?:就行|就好|吧)?",
        r"(?:\s*[，,]\s*(?:我|好|让我|方便我)*\s*(?:一起|一次|一并|统一)\s*(?:点|确认|批|回复?|答)(?:掉|完|了|就行|就好)*)?\s*(?:$|(?P<end>[。；;！!\n]))|",
        r",\s*(?:please\s+)?(?:(?:give|send|show) me\s+)?(?:one|a|a single) card(?: for (?:both|all|them|all of them))?(?:,?\s*please)?\s*(?:$|(?P<stop>[.;!\n]))",
    ))
});

/// "#58 也给我张卡片，一起点", "#54 和 #55 分两张卡片给我": no more than a wish for a card. The first undid the
/// clicks on two other PRs (real Claude, 12/26).
fn wants_a_card(sentence: &str) -> bool {
    static CARD: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)(?:给|发|出|开|做|弄|放).{0,8}(?:卡片|卡)|卡片.{0,4}给我|",
            r"\b(?:give|send|show|make) (?:me )?.{0,12}\bcards?\b|\bcards? for\b",
        ))
    });
    static THIS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)它|[这那]个|跟|错|不对|\b(?:it|this|that|them|wrong|sorry|meant?)\b")
    });
    matches(&CARD, sentence) && !matches(&THIS, sentence)
}

/// "<link> ，另外两个也在这个仓库", the answer to Quoll's question where the PRs are. It undid the three
/// orders it was asked for (real Claude, 12/26).
fn tells_where(words: &str) -> bool {
    static WHERE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^[\s，,、。]*(?:(?:https://[\w./-]+/pull/\d+|(?:[\w.-]+/[\w.-]+)?#\d+)[\s，,、。和跟与]*)*",
            r"(?:(?:另外|其[他它余]|剩下|[那这])?的?(?:[两俩二三四五六七八九十几]个?)?\s*(?:prs?)?\s*(?:也|都|全)*是?在\s*(?:[这那]|同一)?个?\s*(?:[\w.-]+/)?[\w.-]*\s*(?:仓库|repo)里?(?:的|面)?|",
            r"(?:(?:and )?(?:the )?(?:others?|rest|all|both|other two)(?: of them)? )?(?:is|are)?\s*(?:also |all |both )*in (?:the same|this|that) repo(?:sitory)?(?: too)?)[\s。.!！]*$",
        ))
    });
    matches(&WHERE, own_lines(words).trim())
}

/// The person's own lines without how they want to be asked, where that follows what about.
pub(super) fn without_card_wish(words: &str) -> String {
    let own = own_lines(words);
    all(&ASK_ON_A_CARD).map_or_else(
        || own.clone(),
        |re| re.replace_all(&own, "$end$stop").into_owned(),
    )
}

/// Whether `later`, said after the order to do `action` on the PR at `url`, takes that order back or
/// holds it up.
#[must_use]
pub fn undoes(later: &str, action: Action, url: &str) -> bool {
    is_other_number(later, url)
        || takes_back(later, action) && !only_asks(later) && !is_only_of_others(later, url)
}

/// Whether every sentence that the person typed names PRs, the one at `url` is none of them, and
/// each is an order to merge those or asks for something of theirs: "#3 绿了就合，#4 一样", sent as
/// "Merge #2" was clicked, undid that click (real Claude, 12/26). Nothing else will do: "打错了，是
/// #3" names only the other one too, and means that this one must not be merged.
pub(super) fn is_only_of_others(words: &str, url: &str) -> bool {
    let own = without_card_wish(words);
    let ours = url.rsplit('/').next().unwrap_or_default();
    let sentences: Vec<&str> = own
        .split(['。', '！', '!', '？', '?', '；', ';', '\n'])
        .flat_map(|s| s.split(". "))
        .filter(|s| !s.trim().is_empty())
        .collect();
    // The 后 of "检查通过后合" is no "later", and `once_passed` writes a 都 of its own.
    let as_order = |s: &str| match once_passed(s) {
        Some(order) if !s.contains("都合") => order.replacen("都合并", "合并", 1),
        Some(order) => order,
        None => s.to_owned(),
    };
    let is_order = |order: &str| {
        order
            .split(['。', '\n'])
            .filter(|o| !o.trim().is_empty())
            .all(|o| Action::Merge.asked_for(o) && is_plain(o, Action::Merge))
    };
    let holds_nothing = |s: &str| !matches(&NOT, &without(&PRAISE, s)) && !matches(&BEYOND, s);
    !sentences.is_empty()
        && sentences.iter().all(|s| {
            let named = numbers(s);
            let order = as_order(s);
            let known = || {
                is_same_too(s)
                    || wants_a_card(s) && holds_nothing(s)
                    || matches(&OF_IT, s) && holds_nothing(s)
                    || is_order(&order) && holds_nothing(&order)
            };
            !named.is_empty() && !named.contains(ours) && (holds_it(s) || known())
        })
}

/// Whether `sentence` begins with a PR and holds up that one: "#8 我还要补一行，先别合" and "#1 等 Selma
/// 点头再合", sent right after a click on other PRs, undid the click (real Claude, 12/26).
fn holds_it(sentence: &str) -> bool {
    static HOLDS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(concat!(
            r"(?i)^\s*(?:[\w.-]+/[\w.-]+)?#\d+(?:.*[\s，,、])?(?:这个|那个|还|暂时|先|你|都不急)*",
            r"(?:(?:别|不要|不)(?:急着?)?合(?:并)?|放(?:着|一放)|等\s*[^，,]{1,20}(?:点头|同意|看过|看完|回复|确认|批准|通过)了?(?:以后|之后|后)?(?:再|才)(?:合(?:并)?|说))[了吧\s]*$|",
            // It cancelled the click on #65, whose conflict was being solved.
            r"^\s*(?:[\w.-]+/[\w.-]+)?#\d+\s*(?:的(?:合并)?冲突)?(?:这个|那个|你|也|就|先|暂时|还)*(?:别|不要|不用|不)(?:急着?|去)?(?:解决?|处理|动|碰)(?:合并)?(?:冲突)?[了吧\s]*$|",
            r"^\s*(?:please\s+)?(?:don['’]?t|do not) (?:solve|resolve|fix) (?:the )?(?:merge )?conflicts? (?:in|of|on) #\d+(?: yet)?\s*[.]?\s*$|",
            r"^\s*(?:please\s+)?(?:(?:don['’]?t|do not) merge|hold|leave)\s+#\d+(?:\s+(?:yet|open|for now))?\s*[.]?\s*$",
        ))
    });
    static MORE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)其[他它余]|剩|都|全|所有|每|一起|它|这[两三几些]|错|\b(?:all|both|others?|rest|it|them|too)\b",
        )
    });
    matches(&HOLDS, sentence) && !matches(&MORE, sentence) && numbers(sentence).len() == 1
}

/// "#3!", sent alone after an order for the PR at `url`: the number was wrong.
pub(super) fn is_other_number(words: &str, url: &str) -> bool {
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
    fn a_question_takes_nothing_back() {
        let url = "https://github.com/acme/app/pull/17";
        for words in [
            "现在还有哪些 PR 没合？",
            "还有哪些没合？",
            "https://github.com/acme/app/pull/18 ，另外两个也在这个仓库",
            "https://github.com/acme/app/pull/17，都在这个仓库",
            "都在 acme/app 仓库里",
            "the others are in the same repo",
            "还有几个 PR 开着？",
            "哪些可以合？",
            "#18、#19、#20 检查都过了吗？",
            "#17 合了吗？",
            "#17 现在怎么样了？",
            "Which PRs are still open?",
            "Are #17 and #18 merged yet?",
        ] {
            assert!(!undoes(words, Action::Merge, url), "{words}");
        }
        for words in [
            "还有哪些没合？先别合",
            "还有哪些 PR 没看？都先放着",
            "为什么 #17 要合？",
            "#17 检查过了吗，没过就别合",
            "哪些不该合？",
            "https://github.com/acme/app/pull/18，先别合",
            "https://github.com/acme/app/pull/18 ，另外两个不在这个仓库",
            "https://github.com/acme/app/pull/18 才对",
            "What is #17 for?",
        ] {
            assert!(undoes(words, Action::Merge, url), "{words}");
        }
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
            "#3 我还要补一行，先别合",
            "#3 等 Selma 点头再合",
            "#3 先放着。#4 没问题，合吧",
            "don't merge #3 yet",
            "#9 和 #10 检查通过后合，给我一张卡片，我一起点",
            "#3 和 #4 绿了就合，给我张卡片",
            "merge #3 and #4, one card for both please",
            "#38 也一样",
            "#38 先别解决冲突",
            "#38 的冲突你先别处理",
            "don't resolve the conflicts in #3 yet",
            "#58 也给我张卡片，一起点",
            "#54 和 #55 分两张卡片给我",
            "give me a card for #3",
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
            "#3 先别合，都等一下",
            "#3 合了再合",
            "#3 先别合。这个也是",
            "先别合，#3 有问题",
            "#3 有冲突，先别合它们",
            "#3 和 #4 等 Selma 点头再合，其他的也是",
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
            "给我一张卡片，我一起点",
            "#3 给我张卡片，其他的先放着",
            "#3 先给我张卡片",
            "#3 先别解决冲突，都先放着",
            "#3 和它先别解决冲突",
            "打错了，是 #3，给我张卡片",
            "#3 给我张卡片，跟它一起点",
            "合并 #3，给我一张卡片，跟它一起点",
            "#3 检查通过后都合",
            "#3 和 #4 检查通过后再合，其他的也是",
            "合并 #3，给我一张卡片，先别合",
            "合并 #2 和 #3，给我一张卡片，我一起点",
        ] {
            assert!(!of_others(words), "{words}");
        }
    }
}
