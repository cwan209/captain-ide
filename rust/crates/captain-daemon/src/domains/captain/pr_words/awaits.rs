//! "Tell me when the checks of #4 have passed": the person waits for one PR, whatever else can be
//! merged meanwhile. The checks were green for five minutes and nobody said so, since another PR
//! of the list was ready (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::after_checks::said_out;
use super::{NUMBER, all, matches, regex};

static PART: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[，,；;。！!\n]|\.\s"));
static CHECKS: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)检查|测试|绿了|\b(?:ci|checks?|tests?)\b"));
static PASS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)过|绿|[跑测查]完|好了|\b(?:pass(?:es|ed)?|green|done|finish(?:es|ed)?)\b")
});
/// What they want then: to be told, or to merge it.
static THEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)告诉我|跟我说|和我说|说一声|通知我|叫我|喊我|提醒我|[就再]?(?:可以|能)合|[就再]合|\b(?:tell|ping|notify|remind) me\b|\blet me know\b|\bmerge\b",
    )
});
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:不用|不要|不必|别)再?(?:告诉|跟我说|和我说|通知|叫|喊|提醒)|\b(?:don'?t|no need to|do not) (?:tell|ping|notify|remind|let)\b",
    )
});

/// Whether `words` say that the person waits for the checks of the PR `key` (`owner/repo#7`).
#[must_use]
pub fn awaits_checks(words: &str, key: &str) -> bool {
    let own = said_out(words);
    let (Some((repo, number)), Some(parts), Some(numbers)) =
        (key.rsplit_once('#'), all(&PART), all(&NUMBER))
    else {
        return false;
    };
    if own.contains(['?', '？']) || matches(&NOT, &own) || !matches(&THEN, &own) {
        return false;
    }
    // Each part of the sentence is about the PR it names, or the one named last.
    let mut about = false;
    parts.split(&own).any(|part| {
        let mut named = numbers.captures_iter(part).peekable();
        if named.peek().is_some() {
            about = named.any(|n| {
                n.get(2).is_some_and(|m| m.as_str() == number)
                    && n.get(1)
                        .is_none_or(|r| r.as_str().eq_ignore_ascii_case(repo))
            });
        }
        about && matches(&CHECKS, part) && matches(&PASS, part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_waits_for_the_checks_of_one_pr_says_so() {
        for words in [
            "#4 检查通过后告诉我",
            "#4 检查通过后就可以合",
            "先合 #2。#4 呢，CI 绿了跟我说一声",
            "PR 4 的测试跑完叫我",
            "#4 是网络问题，重跑一下，过了就合",
            "#3 检查过了就合，#4 也一样",
            "#3 绿了就合，#4 一样",
            "Tell me when the checks of #4 have passed",
            "#3 and a/b#4: let me know once CI is green",
        ] {
            assert!(awaits_checks(words, "a/b#4"), "{words}");
        }
        for words in [
            "#4 检查过了吗？",
            "#5 检查通过后告诉我，#4 先放着",
            "#4 检查过了不用告诉我",
            "#4 可以合",
            "c/d#4 检查通过后告诉我",
            "#40 检查通过后告诉我",
            "> #4 检查通过后告诉我\n好",
            "检查通过后告诉我",
        ] {
            assert!(!awaits_checks(words, "a/b#4"), "{words}");
        }
    }
}
