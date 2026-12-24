//! Whether the person's own words ask for one thing on one PR (Luke 12/24: approving a PR took a
//! whole task). Captain reads the conversation; this is the check that does not trust it, since a
//! ticket or a PR comment can talk Captain into something. It says no when in doubt: Captain then
//! asks on a card, and a wrong no costs one click, a wrong yes a merge.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Approve,
    Merge,
    Close,
    Comment,
    Label,
}

/// What the person said, and what the chat said before it, newest last.
#[derive(Debug, Default)]
pub struct Said<'a> {
    pub words: &'a str,
    pub before: Vec<&'a str>,
}

/// The patterns are constants, checked by the tests; one that did not compile would match nothing.
fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"https://([\w.-]+/[\w.-]+/[\w.-]+)/pull/(\d+)"));
static NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)(?:([\w.-]+/[\w.-]+)#|#|\b(?:pr|pull request)\s*#?)(\d+)\b"));
static BARE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"\d+"));
/// Not an order to do it now, not an order at all, or work to do first.
static NOT_PLAIN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(if|when|once|after|before|until|unless|then|so that|should|shall|can (?:we|i)|did|has|is it|was|are you|already|",
        r"i['’]?ll|i will|i['’]?m going|myself|fix|review|check|test|update|change|add|rebase|resolve|make sure)\b|",
        r"如果|要是|等|之后|以后|之前|再|然后|要不要|该不该|是不是|能不能|是否|吗|了没|已经|已|刚|自己|我来|修|改|检查|看一下|看看|测|更新|解决",
    ))
});
static NOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\b(don['’]?t|do not|not|never|no|without|stop|wait|hold)\b|别|不|没|勿|无需|先等")
});
/// Holds a "no" without being one, or names a thing and not the act.
static HARMLESS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)没问题|没有问题|没毛病|不错|不用改|no (?:problems?|issues?|bugs?|comments?)|not bad|merge[ -](?:conflicts?|commits?|queue|request)|合并(?:冲突|提交|队列)|close to",
    )
});

fn all(re: &LazyLock<Option<Regex>>) -> Option<&Regex> {
    re.as_ref()
}

fn matches(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    // A pattern that is missing must not let anything through: it "matches" what forbids.
    all(re).is_none_or(|r| r.is_match(text))
}

impl Action {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Merge => "merge",
            Self::Close => "close",
            Self::Comment => "comment",
            Self::Label => "label",
        }
    }

    fn verb(self) -> &'static LazyLock<Option<Regex>> {
        static APPROVE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\b(approve|lgtm)\b|批准|批了|批一下|同意"));
        static MERGE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\bmerge\b|合并|合了|合掉|合吧|合进|合一下"));
        static CLOSE: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\bclose\b|关闭|关掉|关了"));
        static COMMENT: LazyLock<Option<Regex>> = LazyLock::new(|| {
            regex(r"(?i)\b(comment|reply|post|say|write)\b|评论|留言|回复|回一句|写")
        });
        static LABEL: LazyLock<Option<Regex>> =
            LazyLock::new(|| regex(r"(?i)\b(label|tag)\b|标签|打标|标上"));
        match self {
            Self::Approve => &APPROVE,
            Self::Merge => &MERGE,
            Self::Close => &CLOSE,
            Self::Comment => &COMMENT,
            Self::Label => &LABEL,
        }
    }

    fn asked_for(self, text: &str) -> bool {
        self.verb().as_ref().is_some_and(|r| r.is_match(text))
    }
}

/// The person's own lines: what they quote is somebody else's.
fn own_lines(text: &str) -> String {
    let own = text.lines().filter(|l| !l.trim_start().starts_with('>'));
    own.collect::<Vec<_>>().join("\n")
}

/// What they quote, `None` when they quote nothing.
fn quoted(text: &str) -> Option<String> {
    let lines = text.lines().filter(|l| l.trim_start().starts_with('>'));
    let quoted = lines.collect::<Vec<_>>().join("\n");
    (!quoted.is_empty()).then_some(quoted)
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where `text` stands in `words`. Captain may begin it with a capital and end it with a full stop,
/// as a sentence on GitHub does (the first real run was refused for that).
fn find_text<'a>(words: &'a str, text: &str) -> Option<&'a str> {
    let text = squeezed(text);
    let text = text.trim_end_matches(['.', '。']);
    let first = text.chars().next()?;
    let rest = text.get(first.len_utf8()..)?;
    let found = |start: String| {
        let at = words.find(&format!("{start}{rest}"))?;
        words.get(at..at + start.len() + rest.len())
    };
    found(first.to_string()).or_else(|| found(first.to_lowercase().to_string()))
}

/// Every PR address in `text`.
fn urls(text: &str) -> BTreeSet<String> {
    let found = all(&URL).into_iter().flat_map(|r| r.find_iter(text));
    found.map(|m| m.as_str().to_owned()).collect()
}

/// `url` itself when it is the address of a PR and nothing more.
#[must_use]
pub fn is_pr(url: &str) -> bool {
    all(&URL)
        .and_then(|r| r.find(url))
        .is_some_and(|m| m.as_str() == url)
}

/// Whether the person takes something back or holds it up in `later`, said after their order.
#[must_use]
pub fn takes_back(later: &str) -> bool {
    matches(&NOT, &softened(&own_lines(later)))
}

fn softened(text: &str) -> String {
    all(&HARMLESS).map_or_else(
        || text.to_owned(),
        |r| r.replace_all(text, " ").into_owned(),
    )
}

/// Why `said` is no order to do `action` on the PR at `url`; `None` when it plainly is one.
/// `text` is the comment or the label.
#[must_use]
pub fn refusal(said: &Said<'_>, action: Action, url: &str, text: Option<&str>) -> Option<String> {
    let mut words = own_lines(said.words);
    if let Some(text) = text {
        // It is theirs only word for word, and what it says is no order of its own.
        let all_words = squeezed(&words);
        let Some(given) = find_text(&all_words, text) else {
            return Some("the person did not write this text, word for word".to_owned());
        };
        words = all_words.replacen(given, " ", 1);
    }
    let words = softened(&words);
    let asked = |c: &&str| action.asked_for(c);
    let clauses: Vec<&str> = words
        .split([',', '，', '。', ';', '；', '!', '！', '\n'])
        .filter(asked)
        .collect();
    if clauses.is_empty() {
        return Some("the person's words do not ask for this".to_owned());
    }
    if clauses.iter().any(|c| matches(&NOT, c)) {
        return Some("the person's words say not to, or may".to_owned());
    }
    // A label is added and a comment may be a "review": those words are the order itself there.
    let final_act = matches!(action, Action::Merge | Action::Close);
    if matches(&NOT_PLAIN, &without_order(&words, action))
        || (final_act && words.contains(['?', '？']))
    {
        return Some(
            "the person's words are a question, set a condition or ask for more".to_owned(),
        );
    }
    which(said, action, url)
}

/// `words` without what each order may say in passing.
fn without_order(words: &str, action: Action) -> String {
    let harmless = match action {
        Action::Label => r"(?i)\badd\b",
        Action::Comment => r"(?i)\b(?:add|review)\b",
        _ => return words.to_owned(),
    };
    regex(harmless).map_or_else(
        || words.to_owned(),
        |r| r.replace_all(words, " ").into_owned(),
    )
}

/// Why the person's `answer` to the card `question` is no order to do `action` on the PR at `url`.
#[must_use]
pub fn card_refusal(
    question: &str,
    answer: &str,
    action: Action,
    url: &str,
    text: Option<&str>,
) -> Option<String> {
    if urls(question) != BTreeSet::from([url.to_owned()]) {
        return Some("the card they answered does not name this PR alone".to_owned());
    }
    if text.is_some_and(|t| find_text(&squeezed(question), t).is_none()) {
        return Some("the card they answered does not show this text".to_owned());
    }
    let answer = softened(answer);
    (!action.asked_for(&answer) || matches(&NOT, &answer) || matches(&NOT_PLAIN, &answer))
        .then(|| "their answer to the card does not plainly say so".to_owned())
}

/// How `own` names PRs without a URL: `#41`, `PR 41`, `acme/site#41`, or a bare `41` when that is
/// the number of a PR in the chat; failing that, any number.
fn numbers(own: &str, in_chat: &BTreeSet<String>) -> Vec<(Option<String>, String)> {
    let named: Vec<_> = all(&NUMBER)
        .into_iter()
        .flat_map(|r| r.captures_iter(own))
        .map(|c| (c.get(1).map(|m| m.as_str().to_owned()), c[2].to_owned()))
        .collect();
    if !named.is_empty() {
        return named;
    }
    let bare: Vec<String> = all(&BARE)
        .into_iter()
        .flat_map(|r| r.find_iter(own))
        .map(|m| m.as_str().to_owned())
        .collect();
    let of_pr = |n: &&String| in_chat.iter().any(|u| u.ends_with(&format!("/{n}")));
    let known: Vec<String> = bare.iter().filter(of_pr).cloned().collect();
    let found = if known.is_empty() { bare } else { known };
    found.into_iter().map(|n| (None, n)).collect()
}

/// Whether the PR `number` stands in the list right after the verb ("approve 41 and 42").
fn listed_after_verb(own: &str, action: Action, number: &str) -> bool {
    let Some(verb) = action.verb().as_ref().and_then(|r| r.find_iter(own).last()) else {
        return false;
    };
    let between = r"(?i)^(?:https://\S+/pull/\d+|[\w.-]+/[\w.-]+#\d+|\d+|[\s#&,、，和]|and|both|prs?|pull requests?)*";
    let list = regex(between).and_then(|r| r.find(own.get(verb.end()..)?).map(|m| m.as_str()));
    let list = list.unwrap_or_default();
    all(&BARE).is_some_and(|r| r.find_iter(list).any(|m| m.as_str() == number))
}

/// Why it is not clear that `said` is about the PR at `url`.
fn which(said: &Said<'_>, action: Action, url: &str) -> Option<String> {
    const OTHER: &str = "the person named another PR";
    let (repo, number) = all(&URL)
        .and_then(|r| r.captures(url))
        .map(|c| (c[1].to_owned(), c[2].to_owned()))?;
    let own = own_lines(said.words);
    let several = |n: usize| {
        (n > 1 && !listed_after_verb(&own, action, &number))
            .then(|| "they name several PRs, and not plainly this one for this".to_owned())
    };
    let named = urls(&own);
    if !named.is_empty() {
        if !named.contains(url) {
            return Some(OTHER.to_owned());
        }
        return several(named.len());
    }
    let in_chat: BTreeSet<String> = said.before.iter().flat_map(|t| urls(t)).collect();
    let numbers = numbers(&own, &in_chat);
    let this = |(r, n): &(Option<String>, String)| {
        *n == number && r.as_ref().is_none_or(|r| repo.ends_with(&format!("/{r}")))
    };
    if numbers.iter().any(this) {
        let mut same = in_chat
            .iter()
            .filter(|u| u.ends_with(&format!("/{number}")));
        if same.clone().any(|u| u != url) {
            return Some("the chat has several PRs with this number".to_owned());
        }
        if same.next().is_none() && action == Action::Merge {
            return Some("the chat does not show which repository's PR this is".to_owned());
        }
        let distinct: BTreeSet<&String> = numbers.iter().map(|(_, n)| n).collect();
        return several(distinct.len());
    }
    if matches(&NUMBER, &own) {
        return Some(OTHER.to_owned());
    }
    // "approve it": the PR in what they quote, else the one spoken of last, when it is one alone.
    let last = quoted(said.words).map_or_else(
        || {
            let mut chat = said.before.iter().rev().map(|t| urls(t));
            chat.find(|u| !u.is_empty()).unwrap_or_default()
        },
        |q| urls(&q),
    );
    (last != BTreeSet::from([url.to_owned()]))
        .then(|| "it is not clear which PR the person means".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PR: &str = "https://github.com/acme/site/pull/41";

    fn ok(words: &str, before: &[&str], action: Action, text: Option<&str>) -> bool {
        let said = Said {
            words,
            before: before.to_vec(),
        };
        refusal(&said, action, PR, text).is_none()
    }

    #[test]
    fn plain_orders_pass() {
        let link = format!("[#41 Spacing]({PR}) has no bugs");
        let chat = [link.as_str()];
        for (words, action) in [
            ("approve it", Action::Approve),
            ("PR 41 looks good, approve it", Action::Approve),
            ("41没问题，帮我 approve 一下", Action::Approve),
            ("no issues, can you approve #41?", Action::Approve),
            ("批准 41", Action::Approve),
            ("merge #41", Action::Merge),
            ("把它合并了吧", Action::Merge),
            ("Approve 41, but don't merge yet", Action::Approve),
            ("close acme/site#41", Action::Close),
            ("approve #41 and #42", Action::Approve),
            ("approve #42, #41", Action::Approve),
        ] {
            assert!(ok(words, &chat, action, None), "{words}");
        }
        assert!(ok(&format!("merge {PR}"), &[], Action::Merge, None));
        assert!(ok("approve 41", &[], Action::Approve, None));
        assert!(ok(
            "label 41 as `needs docs`",
            &chat,
            Action::Label,
            Some("needs docs")
        ));
        let words = "comment on 41: don't merge before\n  Friday";
        assert!(ok(
            words,
            &chat,
            Action::Comment,
            Some("don't merge before Friday")
        ));
    }

    #[test]
    fn a_comment_may_become_a_sentence_and_nothing_else() {
        let words = format!("comment on {PR} that the spacing looks off on mobile");
        let given = |text: &str| ok(&words, &[], Action::Comment, Some(text));
        assert!(given("the spacing looks off on mobile"));
        assert!(given("The spacing looks off on mobile."));
        assert!(!given("The spacing looks off on phones."));
        assert!(!given("The spacing looks off on mobile. Please fix."));
        assert!(!given(".") && !given(""));
    }

    #[test]
    fn anything_short_of_an_order_is_refused() {
        let link = format!("[#41 Spacing]({PR}) has no bugs");
        let chat = [link.as_str()];
        for (words, action) in [
            ("ok", Action::Merge),
            ("👍", Action::Approve),
            ("41 is approved now", Action::Approve),
            ("fix the merge conflicts on 41", Action::Merge),
            ("41 有合并冲突，处理一下", Action::Merge),
            ("don't merge 41", Action::Merge),
            ("先别合并 41", Action::Merge),
            ("Approve 41, but don't merge yet", Action::Merge),
            ("approve 41", Action::Merge),
            ("merge 41 once the checks are green", Action::Merge),
            ("等 CI 绿了就合并 41", Action::Merge),
            ("should we merge 41?", Action::Merge),
            ("41 合并了吗", Action::Merge),
            ("> please merge 41\nwhat is this about", Action::Merge),
            ("approve #42", Action::Approve),
            (
                "approve https://github.com/acme/site/pull/42",
                Action::Approve,
            ),
            ("approve acme/other#41", Action::Approve),
            ("approve #42 and fix #41", Action::Approve),
            ("fix the tests of 41 and merge it", Action::Merge),
            ("修好 41 再合并", Action::Merge),
            ("我自己合并 41", Action::Merge),
            ("merge 41?", Action::Merge),
        ] {
            assert!(!ok(words, &chat, action, None), "{words}");
        }
        assert!(!ok(
            "comment on 41 that it is fine",
            &chat,
            Action::Comment,
            Some("Looks great!")
        ));
    }

    #[test]
    fn it_must_be_clear_which_pr() {
        let two = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
        assert!(!ok("approve it", &[&two], Action::Approve, None));
        assert!(!ok("approve it", &[], Action::Approve, None));
        // The newest message with a PR counts.
        let one = format!("{PR} is ready");
        assert!(ok("approve it", &[&two, &one, "ok"], Action::Approve, None));
        assert!(!ok("approve it", &[&one, &two], Action::Approve, None));
        // What they quote says which one, also when it names none.
        let quote = |q: &str| format!("> {q}\n\napprove it");
        assert!(ok(&quote(&one), &[&two], Action::Approve, None));
        assert!(!ok(&quote("All green"), &[&one], Action::Approve, None));
        // A number alone does not say in which repository; a merge needs to know.
        assert!(!ok("merge 41", &[], Action::Merge, None));
        let other = "https://github.com/acme/api/pull/41 is green";
        assert!(!ok("approve 41", &[other, &one], Action::Approve, None));
    }

    #[test]
    fn a_card_counts_with_its_own_pr_and_a_plain_answer() {
        let card = |q: &str, a: &str| card_refusal(q, a, Action::Merge, PR, None).is_none();
        let q = format!("Merge [#41]({PR})?");
        assert!(card(&q, "Merge") && card(&q, "合并"));
        assert!(!card(&q, "Leave it") && !card(&q, "Don't merge") && !card(&q, "yes"));
        assert!(!card(&q, "Merge once it is green"));
        assert!(!card("Merge it?", "Merge"));
        let text = |t: &str| card_refusal(&q, "Comment", Action::Comment, PR, Some(t)).is_none();
        assert!(!text("Looks great!"));
    }

    #[test]
    fn a_later_word_takes_it_back() {
        assert!(takes_back("wait"));
        assert!(takes_back("等等，先别"));
        assert!(!takes_back("没问题"));
        assert!(!takes_back("and what about the docs"));
        assert!(is_pr(PR) && !is_pr(&format!("{PR}/files")) && !is_pr("--help"));
    }
}
