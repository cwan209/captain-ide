//! "#1 检查通过后就可以合": an order with one condition, which the daemon can see for itself. It was
//! refused when the checks were green, and a card asked the same again (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::{NUMBER, URL, all, matches, own_lines, regex, replaced, without};

static SENTENCE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[^。；;！!\n]+"));
/// The condition with the merge right after it. "先别合", "没通过" and "合适" are left over then, and
/// make it no order.
static THEN_MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:如果|要是|只要|等)?\s*(?:它|这个)?的?\s*(?:所有|全部)?的?\s*(?:ci|checks?|检查|测试)\s*",
        r"(?:全部?|都)?(?:通过|过|变?绿)了?\s*(?:之后|以后|后|的话)?\s*[，,]?\s*",
        r"你?(?:就|再)?(?:可以|能)?(?:直接|自动)?(把\s*\S+\s*)?合(?:并|掉|进去)?[吧了]*"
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

/// `words` as the plain order they are once the checks have passed; `None` when they hold no such
/// condition. In a sentence that names two PRs it is not certain whose checks are meant.
#[must_use]
pub fn once_passed(words: &str) -> Option<String> {
    let own = own_lines(words);
    let mut found = false;
    let left = all(&SENTENCE)?.replace_all(&own, |c: &regex::Captures<'_>| {
        let said = &c[0];
        let named = [&URL, &NUMBER].into_iter().filter_map(|re| all(re));
        let zh = matches(&THEN_MERGE, said);
        let en = matches(&ONCE, said) && matches(&MERGE, said);
        if !(zh || en) || named.map(|re| re.find_iter(said).count()).sum::<usize>() > 1 {
            return said.to_owned();
        }
        found = true;
        let order = replaced(&THEN_MERGE, said, " $1合并");
        without(&MENDED, &without(&ONCE, &order))
    });
    let left = left.into_owned();
    found.then_some(left)
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Said, refusal};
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
            "#41 检查通过后合适的话再说",
            "#41 检查通过后告诉我",
            "#41 检查通过后，Tom 同意了就合",
            "#41 检查通过后明天合",
            "Don't merge #41 when the checks pass",
            "Tell me when the checks of #41 have passed",
            "> #41 检查通过后就可以合\n好",
            "合 #41",
        ] {
            assert!(!orders(words), "{words}: {:?}", once_passed(words));
        }
    }
}
