//! Whether the person's words ask an agent to write on GitHub. "Comments" is also what many
//! products have, so a sentence counts only when it tells to write and names the place. In doubt it
//! does not: a card costs a click, words that are out are read.

use std::sync::LazyLock;

use regex::Regex;

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static PLACE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\bPRs?\b|pull requests?\b|\bgithub\b|#\d|/(?:pull|issues)/\d|\breviewers?\b|评审")
});
static WRITE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:post|leave|write|add|submit)\b.{0,40}\b(?:comments?|reviews?|reply|replies|answers?)\b",
        r"|\b(?:reply|respond)\b|\banswer\b.{0,40}\b(?:on|reviewers?|comments?)\b|\bcomment on\b",
        r"|回复|答复|留言|留个言|回一下|回个话",
        r"|(?:发|写|留|贴|提).{0,12}(?:评论|评审|意见|review|comment)|评论(?:到|在|一下)"
    ))
});
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\b(?:no|not|never|without|don['’]?t|do not)\b|不要|不用|不必|别|先不|不能|不许")
});
static NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?:#|/pull/|/issues/|(?i:\bPR\s?))(\d+)"));

fn has(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

/// Whether `text` names a PR or an issue, and none of them is `number`.
fn of_others(text: &str, number: u64) -> bool {
    let Some(re) = NUMBER.as_ref() else {
        return true;
    };
    let mut named = re
        .captures_iter(text)
        .filter_map(|c| c.get(1)?.as_str().parse::<u64>().ok())
        .peekable();
    named.peek().is_some() && named.all(|n| n != number)
}

/// Whether one sentence of `text` asks for a comment or an answer on the PR or issue `number`.
pub(super) fn asks_to_write(text: &str, number: u64) -> bool {
    text.split(['\n', '。', '！', '？', '；', ';', '!', '?'])
        .flat_map(|line| line.split(". "))
        .any(|s| has(&PLACE, s) && has(&WRITE, s) && !has(&NOT, s) && !of_others(s, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_that_tell_to_write_there_count() {
        for said in [
            "Fix it and reply on the PR.",
            "Look at #7. Leave a comment on PR #7 with what you found",
            "修好之后在 PR 上回复一下",
            "#7 上 benokafor 问的那个，你帮我回一下吧",
            "把结论发到 https://github.com/acme/app/pull/7 的评论里，写一条评论",
            "answer the reviewer's comments on GitHub",
        ] {
            assert!(asks_to_write(said, 7), "{said}");
        }
        for said in [
            "Address the review comments on PR #7",
            "Review PR #7",
            "Users can reply to a comment and answer on it",
            "把 PR #7 的评审意见都改掉",
            "Fix it, but do not reply on the PR",
            "改完先不回复 PR",
            "在 PR #8 上回复一下",
            "Add comments to the code. Open a PR",
        ] {
            assert!(!asks_to_write(said, 7), "{said}");
        }
    }
}
