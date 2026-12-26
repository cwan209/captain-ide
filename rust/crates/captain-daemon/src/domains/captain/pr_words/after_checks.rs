//! "#1 检查通过后就可以合": an order with one condition, which the daemon can see for itself. It was
//! refused when the checks were green, and a card asked the same again (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::several::asked_sentence;
use super::{NUMBER, URL, all, matches, own_lines, regex, replaced, without};

static SENTENCE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[^。；;！!\n]+"));
/// The condition with the merge right after it. "先别合", "没通过" and "合适" are left over then, and
/// make it no order.
static THEN_MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:也是\s*[，,]\s*|都?是)?(?:如果|要是|只要|等)?\s*(?:它|这个)?的?\s*(?:(?:所有|全部)?的?\s*(?:ci|checks?|检查|测试)\s*",
        r"(?:全部?|都)?(?:通过|过|变?绿)了?|(?:全部?|都)?(?:通过|过)了?\s*(?:ci|检查|测试)|(?:全部?|都)?变?绿了)",
        r"\s*(?:之后|以后|后|的话)?\s*[，,]?\s*",
        r"你?(?:就|再)?(?:可以|能)?(?:直接|自动)?(把\s*\S+\s*)?合(?:并|掉|进去)?(?:就行|就好|即可)?[吧了]*"
    ))
});
static ONCE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:once|when|after|as soon as|if)\s+(?:(?:the|all|its)\s+)*(?:checks|ci|tests)\s+",
        r"(?:(?:have|has|are|is|all)\s+)*(?:pass(?:es|ed)?|green)\b"
    ))
});
static MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?i)\bmerge\b"));
/// Why the checks run again.
static MENDED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:我|刚|已经?|都|[照按]你?[写说提]的)*(?:改|修|推|补|处理)(?:好|完|上去)?了|",
        r"\bi(?:'ve| have)? (?:just )?(?:fixed|changed|pushed) it(?: as you (?:wrote|said|asked))?\b"
    ))
});

/// "#2 是网络问题，重跑一下，过了就合": the checks run again, so it is they that have to pass.
static RUN_AGAIN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:(?:这次|刚才|上次)?\s*(?:没过|没通过|失败了?|挂了|红了)?\s*(?:应该|可能|只|就)?是?(?:网络|网|超时|runner)(?:的?问题|抖动|超时|断了|挂了)?\s*[，,]\s*)?",
        r"(?:你|帮我|给我|先|再|让它|把(?:它|ci|检查|测试))*\s*(?:重新?跑|再跑)(?:一[下次遍])?(?:\s*(?:ci|检查|测试))?(?:吧)?\s*[，,]\s*",
        r"((?:全部?|都)?(?:通过|过|变?绿)了)"
    ))
});
/// "#3 检查过了就合，#4 也一样": the second PR gets the same words as the first.
static SAME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)((?:[\w.-]+/[\w.-]+)?#\d+)([^#，,。；;！!？?\n]+)[，,]\s*(?:然后|还有|和)?\s*",
        r"((?:[\w.-]+/[\w.-]+)?#\d+)\s*(?:也|都)?(?:一样|是|同样|同理|这样|照办)(?:处理)?(?:吧)?\s*($|[。；;！!\n])"
    ))
});
/// An order that names its PR first. With two of them only the verb first says which is whose.
static PR_FIRST: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)^\s*((?:[\w.-]+/[\w.-]+)?#\d+)\s*合并\s*$"));

/// The person's own lines with what they left out said: which checks, and what "the same" is.
pub(super) fn said_out(words: &str) -> String {
    let own = replaced(&RUN_AGAIN, &own_lines(words), " 检查$1");
    replaced(&SAME, &own, "$1$2。$3$2$4")
}

/// Whether the PRs that `said` names stand on one side of its condition: then each waits for its own
/// checks. "#40 检查通过后合 #41" leaves open whose are meant.
fn on_one_side(said: &str) -> bool {
    static JOINED: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)^\s*#(?:\s*(?:[、,，和与跟&]|and)*\s*#)*\s*(?:这\s*\S{1,2}\s*个)?\s*$")
    });
    let plain = replaced(&NUMBER, &replaced(&URL, said, "#0"), "#");
    let Some(then) = all(&THEN_MERGE).and_then(|re| re.find(&plain)) else {
        // In English the condition has no place for a PR.
        return true;
    };
    let before = plain.get(..then.start()).unwrap_or_default();
    // "把 #2 合了" is in the match itself.
    let after = plain.get(then.start()..).unwrap_or_default();
    !before.contains('#') || (!after.contains('#') && matches(&JOINED, before))
}

/// `words` as the plain order they are once the checks have passed; `None` when they hold no such
/// condition.
#[must_use]
pub fn once_passed(words: &str) -> Option<String> {
    let own = said_out(words);
    let mut found = false;
    let left = all(&SENTENCE)?.replace_all(&own, |c: &regex::Captures<'_>| {
        let said = &c[0];
        let named = [&URL, &NUMBER].into_iter().filter_map(|re| all(re));
        let zh = matches(&THEN_MERGE, said);
        let en = matches(&ONCE, said) && matches(&MERGE, said);
        let several = named.map(|re| re.find_iter(said).count()).sum::<usize>() > 1;
        if !(zh || en) || (several && !on_one_side(said)) {
            return said.to_owned();
        }
        found = true;
        // "#2 和 #3 合并" could be to make one of the two.
        let merge = if several && zh {
            " $1都合并"
        } else {
            " $1合并"
        };
        let order = replaced(&THEN_MERGE, said, merge);
        let order = without(&MENDED, &without(&ONCE, &order));
        replaced(&PR_FIRST, &order, "合并 $1")
    });
    // "改了。#1 重跑一下，绿了就合": also in a sentence of its own.
    found.then(|| without(&MENDED, &left))
}

/// Whether the card `question` asks about a merge once the checks have passed.
#[must_use]
pub fn asks_for_later(question: &str) -> bool {
    let first = question.lines().find(|l| !l.trim().is_empty());
    let waits = |t: &str| once_passed(&t.replace(['?', '？'], " ")).is_some();
    [asked_sentence(question), first]
        .into_iter()
        .flatten()
        .any(waits)
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Said, card_refusal, refusal};
    use super::*;

    const PR: &str = "https://github.com/acme/app/pull/41";

    fn orders(words: &str) -> bool {
        let left = once_passed(words);
        left.is_some_and(|words| {
            let said = Said {
                words: &words,
                before: vec![PR],
                ..Said::default()
            };
            refusal(&said, Action::Merge, PR, None).is_none()
        })
    }

    #[test]
    fn once_the_checks_passed_it_is_a_plain_order() {
        for words in [
            "#41 检查通过后就可以合",
            "#41 我改好了，检查通过后就可以合",
            "照你写的改好了，#41 检查通过后就可以合",
            "已经按你说的改了，等检查过了把 #41 合了",
            "等 CI 绿了就把 #41 合了",
            "#41 的检查都过了的话，直接合并吧。",
            "Merge #41 once the checks have passed",
            "Once CI is green, merge #41",
            "#41 是网络问题，重跑一下，过了就合",
            "#41 重跑一下检查，绿了就合",
            "#41 检查过了就合，#42 也一样",
            "#41 绿了就合，#42 一样",
            "检查通过后就合并 #41、#42 和 #43",
            "#41 也是，绿了就合",
            "#42 和 #41 绿了就合",
            "Merge #41 and #42 once the checks have passed",
            "#42 绿了就合，#41 一样",
            "改了。#41 这次没过是网络问题，重跑一下，绿了就合",
            "#41 过了检查直接合就行",
            "#42 检查过了就合，#41 也一样。",
            "I've fixed it. Merge #41 when all checks pass, please",
        ] {
            assert!(orders(words), "{words}: {:?}", once_passed(words));
        }
    }

    #[test]
    fn anything_else_in_it_makes_it_no_order() {
        for words in [
            "#41 检查通过后先别合",
            "还没改好，#41 检查通过后就可以合",
            "Tom 说改好了，#41 检查通过后就可以合",
            "#41 检查没通过就合",
            "#41 检查通过后就可以合吗？",
            "#40 检查通过后合 #41",
            "#40 检查通过后把 #41 合了",
            "看 #40，检查通过后合 #41",
            "不是检查通过后合并 #41",
            "#41 检查通过后合适的话再说",
            "#41 检查通过后告诉我",
            "#41 检查通过后，Tom 同意了就合",
            "#41 检查通过后明天合",
            "Don't merge #41 when the checks pass",
            "Tell me when the checks of #41 have passed",
            "> #41 检查通过后就可以合\n好",
            "合 #41",
            "#41 重跑一下，过了告诉我",
            "#41 重跑一下，Tom 过了就合",
            "#41 过了就合",
            "#41 没绿了就合",
            "没改了。#41 绿了就合",
            "#41 绿了告诉我",
            "#41 绿了，先别合",
            "#42 检查过了就合，#41 不一样",
            "#42 检查过了就合，#41 也一样吗？",
            "#42 检查过了先别合，#41 也一样",
            "#42 检查过了告诉我，#41 也一样",
            "#42 检查过了就合，#41 也是坏的",
        ] {
            assert!(!orders(words), "{words}: {:?}", once_passed(words));
        }
    }

    fn site(n: u32) -> String {
        format!("https://github.com/acme/app/pull/{n}")
    }

    /// Which of #1 to #5 a click on `answer` merges, once their checks have passed.
    fn clicked(question: &str, answer: &str) -> Vec<u32> {
        let answer = once_passed(answer).unwrap_or_else(|| answer.to_owned());
        let given =
            |n: &u32| card_refusal(question, &answer, Action::Merge, &site(*n), None).is_none();
        (1..=5).filter(given).collect()
    }

    /// The two cards of the real run: the click did nothing (12/26).
    #[test]
    fn a_card_for_several_may_have_the_condition() {
        let list: Vec<String> = (2..=5).map(|n| format!("- {} ：README", site(n))).collect();
        let list = list.join("\n");
        for (question, answer) in [
            (
                "检查通过后就合并 #2、#3、#4 和 #5 这四个 PR 吗？",
                "四个都是检查通过后就合并",
            ),
            (
                "检查通过后就合并 #2、#3、#4、#5 吗？",
                "检查通过后就合并 #2、#3、#4、#5",
            ),
            ("Merge #2, #3, #4 and #5 once the checks pass?", "Merge all"),
        ] {
            let card = format!("{question}\n{list}");
            assert!(asks_for_later(&card), "{question}");
            assert_eq!(clicked(&card, answer), [2, 3, 4, 5], "{question}");
            assert_eq!(clicked(&card, "先都不合并"), [0; 0], "{question}");
        }
        let card = format!("四个都看过了。检查通过后就合并 #2、#3、#4、#5 吗？\n{list}");
        assert!(asks_for_later(&card));
        assert!(!asks_for_later(&format!(
            "合并 #2、#3、#4、#5 吗？\n{list}"
        )));
        // Whose checks is not said: no click on it counts.
        let card = format!("#2 检查通过后合并 #3、#4、#5 吗？\n{list}");
        assert_eq!(clicked(&card, "合并"), [0; 0]);
    }
}
