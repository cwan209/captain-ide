//! "改掉，改的 agent 自己回 Paul": the person names whom to answer and not where. It was put on a card
//! once more (real Claude, 12/26). The place is clear when exactly one of those who wrote on the PR
//! has that name, and nobody of that name wrote on another PR of the task. In doubt it is a card.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::asked::{has, own_lines, regex};

/// An agent is told to do it, and whom to answer.
static ANSWER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:agent|它|worker|leader)(?:们)?\s*(?:也|就|再|自己|直接|顺便|来)*\s*(?:回复?|答复)\s*@?([a-z][a-z0-9-]{2,})",
        r"|\b(?:have|let) (?:it|the agent|the worker|the leader) (?:reply to|respond to|answer) @?([a-z][a-z0-9-]{2,})",
        r"|\bthe (?:agent|worker|leader) (?:should|can|may) (?:reply to|respond to|answer) @?([a-z][a-z0-9-]{2,})"
    ))
});
/// Somebody else than the agent does it, or only later, or it is a question.
static UNSURE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[我你您吗呢?？]|不|别|勿|没|先|等|再说|如果|要是|是否|除非|草稿|微信|邮件|电话|当面|",
        r"\b(?:no|not|never|without|don['’]?t|i|me|my|you|if|unless|until|before|wait|first|draft|slack|teams|jira|mail|email|chat|offline)\b"
    ))
});
static SENTENCE: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[^。！!？?；;\n]+[？?]?"));

/// The names of those whom `text` tells an agent to answer.
pub(super) fn to_answer(text: &str) -> BTreeSet<String> {
    let own = own_lines(text);
    let (Some(sentences), Some(answer)) = (SENTENCE.as_ref(), ANSWER.as_ref()) else {
        return BTreeSet::new();
    };
    sentences
        .find_iter(&own)
        .flat_map(|m| m.as_str().split_inclusive(". "))
        .filter(|s| !has(&UNSURE, s))
        .flat_map(|s| answer.captures_iter(s))
        .filter_map(|c| c.iter().skip(1).flatten().next())
        .map(|name| name.as_str().to_lowercase())
        .collect()
}

#[derive(Deserialize)]
struct Login {
    login: String,
}
#[derive(Deserialize)]
struct By {
    author: Option<Login>,
}
#[derive(Deserialize)]
struct Written {
    author: Login,
    comments: Vec<By>,
    reviews: Vec<By>,
}

/// Who wrote on a PR beside the one who opened it and bots, by `gh pr view`'s answer; `None` when
/// that cannot be read.
pub(super) fn others(json: &str) -> Option<BTreeSet<String>> {
    let w = serde_json::from_str::<Written>(json).ok()?;
    let mut found = BTreeSet::new();
    for by in w.comments.iter().chain(&w.reviews) {
        // An account that is gone has no name, and was somebody.
        let login = by.author.as_ref().map_or("", |a| a.login.as_str());
        if login != w.author.login && !login.ends_with("[bot]") {
            found.insert(login.to_lowercase());
        }
    }
    Some(found)
}

/// How many of `logins` one of `names` may stand for.
pub(super) fn meant(names: &BTreeSet<String>, logins: &BTreeSet<String>) -> usize {
    let is = |login: &&String| names.iter().any(|n| login.contains(n.as_str()));
    logins.iter().filter(is).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_told_to_answer_somebody_by_name() {
        for said in [
            "Paul 说得对，改掉，改的 agent 自己回 Paul",
            "改完让它回 Paul 一声",
            "加上，让 agent 回复 @paul",
            "Paul is right, fix it and have the agent reply to Paul",
            "Fix it. The worker should answer paul.",
        ] {
            assert_eq!(to_answer(said), BTreeSet::from(["paul".into()]), "{said}");
        }
        for said in [
            "Paul 说得对，改掉",
            "改完我自己回 Paul",
            "改完告诉我，你回 Paul",
            "别让它回 Paul",
            "先让我看看再让它回 Paul",
            "要让它回 Paul 吗",
            "让它回 Paul？",
            "让它写个草稿回 Paul",
            "让它回主页",
            "> 让它回 Paul\n改掉",
            "Do not let it answer Paul",
            "Let it answer Paul on Slack",
            "Let me know when it answers Paul",
        ] {
            assert!(to_answer(said).is_empty(), "{said}");
        }
    }

    #[test]
    fn a_name_is_one_of_those_who_wrote() {
        let names = BTreeSet::from(["paul".to_owned()]);
        let of = |logins: &[&str]| logins.iter().map(|l| (*l).to_owned()).collect();
        assert_eq!(meant(&names, &of(&["pauldietz", "annakovacs"])), 1);
        assert_eq!(meant(&names, &of(&["pauldietz", "paula"])), 2);
        assert_eq!(meant(&names, &of(&["annakovacs"])), 0);
    }

    #[test]
    fn who_opened_it_and_bots_are_nobody_else() {
        let json = r#"{"author":{"login":"luke"},"comments":[{"author":{"login":"luke"}},
            {"author":{"login":"ci[bot]"}}],"reviews":[{"author":{"login":"PaulDietz"}}]}"#;
        assert_eq!(others(json), Some(BTreeSet::from(["pauldietz".into()])));
        assert_eq!(others("{}"), None);
        let gone = r#"{"author":{"login":"luke"},"comments":[{"author":null}],"reviews":[]}"#;
        assert_eq!(others(gone).map(|o| o.len()), Some(1));
    }
}
