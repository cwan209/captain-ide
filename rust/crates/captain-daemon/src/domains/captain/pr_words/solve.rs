//! "合了吧，有冲突就先解决": what an order to merge may say about conflicts.

use std::sync::LazyLock;

use regex::Regex;

use super::{Action, all, own_lines, regex, without};

/// Only what to do about them. "Solve it or leave it" and "解决不了就算了" leave words over, and those
/// make it no plain order.
static SOLVE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:如果|要是|若)?还?有(?:合并)?冲突(?:的话)?[，, ]*(?:你|就|请|先|自己|直接)*(?:解决|处理|修|解)(?:一下|掉|好|了)?[，, ]*(?:(?:之?后)?再)?|",
        r"解(?:决)?完(?:了|之?后)?(?:就|再)?(?:接着|继续)合并?|",
        r"(?:你|请|先|自己)*(?:把冲突|解决冲突|处理冲突)(?:解决|处理)?(?:一下|掉|好|了)?[，, ]*(?:然后)?(?:(?:之?后)?再)?|",
        r"\b(?:and |but )?if (?:there (?:is|are)|there['’]s|it has|they have) (?:an?y? )?(?:merge )?conflicts?,? (?:please |just |first )*(?:resolve|fix|solve) (?:it|them|those|that)\b(?: first)?|",
        r"\b(?:and |then |but )?(?:please )?(?:resolve|fix|solve) (?:any |the |all )?(?:merge )?conflicts?\b(?: first)?(?: if (?:there are )?any\b)?(?:,? (?:and )?then\b)?",
    ))
});

/// That nobody has to ask them again. "三个都合了吧，有冲突就解掉，不用再问我" was refused, and so it was
/// asked about (real Claude, 12/25).
static UNASKED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:就|都)?(?:不用|不必|不需要|无需|别|不要)\s*再?(?:来|回来)?(?:问我|找我确认|跟我确认|和我确认|问|确认)了?(?:[，, ]|$|[。；;！!\n])|",
        r"\b(?:and |then )?(?:no need to|you (?:do not|don['’]?t) (?:need|have) to|(?:do not|don['’]?t)) (?:ask|check with) (?:me )?(?:again|first)?\b",
    ))
});

/// `words` without these two, where the order is to merge.
pub(super) fn without_solving(words: &str, action: Action) -> String {
    if action == Action::Merge {
        without(&UNASKED, &without(&SOLVE, words))
    } else {
        words.to_owned()
    }
}

/// Whether the person said to solve conflicts first: the solution is then what they asked for, and
/// needs no new word (real Claude, 12/25: "#8 也合了吧，有冲突就先解决" was asked about again).
#[must_use]
pub fn says_to_solve(words: &str) -> bool {
    all(&SOLVE).is_some_and(|r| r.is_match(&own_lines(words)))
}

#[cfg(test)]
mod tests {
    use super::super::takes_back;
    use super::super::tests::{PR, ok};
    use super::{Action, says_to_solve};

    /// The order of the real run.
    #[test]
    fn nobody_has_to_ask_again() {
        let chat = [format!("{PR} is ready")];
        let chat = [chat[0].as_str()];
        for words in ["合了吧，不用再问我了", "merge 41, no need to ask me again"] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
            assert!(!takes_back(words, Action::Merge), "{words}");
        }
        for words in [
            "不用再问我",
            "41 先别合，不用再问我",
            "合并 41 前别问我以外的人",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
    }

    #[test]
    fn an_order_may_say_to_solve_conflicts_first() {
        let chat = [format!("{PR} is ready")];
        let chat = [chat[0].as_str()];
        for words in [
            "#41 也合了吧，有冲突就先解决",
            "合并 41，如果有冲突的话你先解决一下",
            "41 有冲突就先处理掉再合并",
            "先解决冲突再合并 41",
            "合了吧，要是有合并冲突就直接解决",
            "merge 41, and resolve any conflicts first",
            "Merge it. If there are conflicts, fix them first",
            "fix the merge conflicts, then merge 41",
            "41 合了吧，有冲突就解掉，不用再问我",
        ] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
            assert!(says_to_solve(words), "{words}");
            assert!(!takes_back(words, Action::Merge), "{words}");
        }
        for words in [
            "41 有合并冲突，处理一下",
            "先解决冲突",
            "解决 41 的冲突",
            "合并 41，有冲突就先别合",
            "合并 41，有冲突就先解决，解决不了就算了",
            "合并 41，有冲突就先问我",
            "fix the merge conflicts on 41",
            "resolve conflicts, then ask me",
            "merge 41 if there are no conflicts",
            "merge 41, if there are conflicts leave it",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
        assert!(!says_to_solve("合了吧") && !says_to_solve("> 有冲突就先解决\n合了吧"));
        assert!(!says_to_solve("合并 41，有冲突就先别合"));
    }
}
