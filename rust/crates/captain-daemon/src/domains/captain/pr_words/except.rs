//! "#3 到 #12 除了 #7 都合了吧": #7 is named, and is just what they do not mean. Once a range could be
//! ordered, it was merged along (exploratory TQ112, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::{BARE, NUMBER, all, matches, regex, replaced, urls, without};

/// The PRs left out, with the words that do it.
static LEFT_OUT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // No comma: "除了 #7，#3 和 #4 都合".
    let prs = r"(?:https?://\S+/pull/\d+|(?:prs? *)?#?\d{1,7})";
    let prs = format!(r"{prs}(?:\s*(?:、|和|跟|与|及|&|\b(?:and|or)\b)\s*{prs})*");
    regex(&format!(
        r"(?i)(?:除了|不包括|不包含|不含|跳过|\b(?:except(?: for)?|apart from|other than|excluding|but not|(?:all|everything) but|skip)\b)\s*{prs}\s*(?:之外|以外|外)?|(?:^|[^删移去解清])除\s*{prs}\s*(?:之外|以外|外)|{prs}\s*(?:除外|之外|以外|不算|不包括在内|跳过|\bexcluded\b)"
    ))
});
/// Something else is left out, or in a way not understood.
static UNCLEAR: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)除了|除外|\b(?:except|apart from|excluding)\b"));

/// `words` without what they leave out; `None` when that is the PR at `url`, or may be.
pub(super) fn without_left_out(words: &str, url: &str) -> Option<String> {
    let number = url.rsplit('/').next().unwrap_or_default();
    for left in all(&LEFT_OUT)?.find_iter(words) {
        let left = left.as_str();
        let numbers = without(&super::URL, left);
        let numbers = replaced(&NUMBER, &numbers, " $2 ");
        let by_number = all(&BARE)?
            .find_iter(&numbers)
            .any(|m| m.as_str() == number);
        if by_number || urls(left).contains(url) {
            return None;
        }
    }
    let rest = replaced(&LEFT_OUT, words, " ");
    (!matches(&UNCLEAR, &rest)).then_some(rest)
}
#[cfg(test)]
mod tests {
    use super::super::{Action, Said, card_refusal, refusal};

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    /// The PRs #3 to #8 that `words` merge. All are Quoll's own.
    fn merged(words: &str) -> Vec<u32> {
        let said = Said {
            words,
            open: (3..=8).map(site).collect(),
            own: (3..=8).map(site).collect(),
            ..Said::default()
        };
        let given = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
        (3..=8).filter(given).collect()
    }

    #[test]
    fn a_pr_left_out_of_a_range_is_not_merged() {
        for words in [
            "#3 到 #8 除了 #7 都合了吧",
            "除了 #7，#3 到 #8 都合了吧",
            "#3 到 #8 除 #7 外都合了吧",
            "#3 到 #8 都合了吧，#7 除外",
            "#3 到 #8 都合了吧，不包括 #7",
            "#3 到 #8 都合了吧，跳过 7",
            "#3 到 #8 都合了吧，#7 留着",
            "#3 到 #8 都合了吧，把 #7 去掉",
            "#3 到 #8 去掉 #7 都合了吧",
            "#3 到 #8 都合，#7 有问题",
            "merge all of #3 to #8 except #7",
            "merge all of #3 to #8, skip #7",
            "merge all of #3 to #8 but #7",
        ] {
            assert_eq!(merged(words), [3, 4, 5, 6, 8], "{words}");
        }
        assert_eq!(merged("#3 到 #8 除了 #5 和 #7 都合了吧"), [3, 4, 6, 8]);
        assert_eq!(merged("#3 到 #8 这 6 个都合了吧"), [3, 4, 5, 6, 7, 8]);
        for words in [
            "#3 到 #8 除了 docs 那个都合了吧",
            "#7 以外的都合了吧",
            "merge everything but #7",
        ] {
            assert!(!merged(words).contains(&7), "{words}");
        }
    }

    #[test]
    fn an_answer_to_a_card_may_leave_one_out() {
        let list: Vec<String> = (3..=6).map(site).collect();
        let q = format!("合并 #3 到 #6 这 4 个 PR 吗？\n{}", list.join("\n"));
        for answer in ["除了 #5 都合并", "都合并，除了 #5", "都合并，#5 除外"] {
            let given =
                |n: &u32| card_refusal(&q, answer, Action::Merge, &site(*n), None).is_none();
            let merged: Vec<u32> = (3..=6).filter(given).collect();
            assert_eq!(merged, [3, 4, 6], "{answer}");
        }
    }
}
