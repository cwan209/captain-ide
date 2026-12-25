//! Whether the person's words ask an agent to write on GitHub. "Comments" is also what many
//! products have, so a sentence counts only when it tells to write and names the place. In doubt it
//! does not: a card costs a click, words that are out are read.

use std::sync::LazyLock;

use regex::Regex;

pub(super) fn regex(pattern: &str) -> Option<Regex> {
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
        r"|(?:发|写|留|贴|提).{0,12}(?:评论|评审|意见|review|comment)|评论(?:到|在|一下)",
        // "Answer me on #3", not "tell me when #3 is done", which is for the chat.
        r"|在\s?(?:这个\s?)?(?:PR|#|GitHub)[^后完了时，,]{0,30}",
        r"(?:回[^后完了时，,]{0,16}一[句声]|[跟和向][^后完了时，,]{1,20}说(?:一声|一下|明))"
    ))
});
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\b(?:no|not|never|without|don['’]?t|do not)\b|不要|不用|不必|别|先不|不能|不许")
});
static NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?:#|/pull/|/issues/|(?i:\bPR\s?))(\d+)"));

pub(super) fn has(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

/// The numbers of the PRs and issues that `text` names.
fn numbers(text: &str) -> Vec<u64> {
    NUMBER.as_ref().map_or_else(Vec::new, |re| {
        re.captures_iter(text)
            .filter_map(|c| c.get(1)?.as_str().parse().ok())
            .collect()
    })
}

/// `text` without what the person quotes. Their click on a card stands in the chat with Quoll's
/// question around it: "Post this comment on #3?" was taken for their request, and an agent's words
/// went out while the card was still open (real Claude, 12/25).
pub(super) fn own_lines(text: &str) -> String {
    let own = text.lines().filter(|l| !l.trim_start().starts_with('>'));
    own.collect::<Vec<_>>().join("\n")
}

/// Whether one sentence of `text` asks for a comment or an answer on the PR or issue `number`.
/// A sentence that names none is about those the rest of `text` names, else about the task's PR if
/// that is its `only` one: "reply on the PR" said about one part let out the words on all of them.
pub(super) fn asks_to_write(text: &str, number: u64, only: bool) -> bool {
    let text = own_lines(text);
    let near = numbers(&text);
    text.split(['\n', '。', '！', '？', '；', ';', '!', '?'])
        .flat_map(|line| line.split(". "))
        .filter(|s| has(&PLACE, s) && has(&WRITE, s) && !has(&NOT, s))
        .any(|s| {
            let here = numbers(s);
            match (here.is_empty(), near.is_empty()) {
                (false, _) => here.contains(&number),
                (true, false) => near.contains(&number),
                (true, true) => only,
            }
        })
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
            "让 agent 自己在 #7 回我一句",
            "改好后在 PR 上跟 Tom 说一声",
            "answer the reviewer's comments on GitHub",
        ] {
            assert!(asks_to_write(said, 7, true), "{said}");
        }
        for said in [
            "Address the review comments on PR #7",
            "Review PR #7",
            "Users can reply to a comment and answer on it",
            "把 PR #7 的评审意见都改掉",
            "Fix it, but do not reply on the PR",
            "改完先不回复 PR",
            "#7 好了回我一句",
            "在 #7 合并后回我一句",
            "跟我说一下 #7 的进度",
            "在 PR #8 上回复一下",
            "Add comments to the code. Open a PR",
        ] {
            assert!(!asks_to_write(said, 7, true), "{said}");
        }
    }

    #[test]
    fn words_without_a_number_are_about_one_pr_only() {
        let said = "修好之后在 PR 上回复一下";
        assert!(asks_to_write(said, 7, true));
        assert!(!asks_to_write(said, 7, false));
        let said = "Look at #7. Fix it and reply on the PR";
        assert!(asks_to_write(said, 7, false));
        assert!(!asks_to_write(said, 8, true));
    }

    #[test]
    fn a_question_quoted_with_its_answer_is_not_the_persons_request() {
        for answer in ["发这条", "先不回复", "Leave it"] {
            let said = format!(
                "Answer to your question a_1:\n> 要在 https://github.com/acme/app/pull/7 上留下面这句评论吗？\n> Done, please reply on #7\n{answer}"
            );
            assert!(!asks_to_write(&said, 7, true), "{answer}");
        }
        let said = "Answer to your question a_1:\n> Which way?\nThe first, and reply on #7";
        assert!(asks_to_write(said, 7, true));
    }
}
