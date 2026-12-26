//! "Post the one for Ana", said in the chat while the card with those words is open. It was refused,
//! since the person had not written the words themselves, and they were sent back to the card to
//! click (real Claude, 12/25).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Action, NOT, NUMBER, all, around_text, is_card_of, is_plain, matches, own_lines};
use super::{PRAISE, regex, spaced, squeezed, without};

/// A person's name or login, in letters or as `@name`.
static NAME: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"@?\b[A-Za-z][\w-]+"));
/// What points at one of several cards, beside a name.
static POINTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\b(?:the|one|for|answer|there)\b|[那这]?[条句段]|的|回答|回\s|就这[么样]|嗯")
});
/// Somebody else posted something, or a pull request is to be opened.
static OTHER: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)[a-z][\w-]*\s*发[了过]|发个?\s*prs?\b|\bprs?\s*发出"));

/// What a card with words to post says around them.
#[must_use]
pub fn about(card: &str, url: &str, text: &str) -> Option<String> {
    around_text(card, text).filter(|a| is_card_of(a, url))
}

/// Whether `words` plainly say to post what the card shows that says `about`. `others` are the
/// other open cards with words to post: while there are any, the words must say which one.
#[must_use]
pub fn agrees_to(words: &str, about: &str, url: &str, others: &[&str]) -> bool {
    let own = spaced(&own_lines(words));
    // "没问题，发吧" holds nothing up.
    if matches(&NOT, &without(&PRAISE, &own)) || matches(&OTHER, &own) || own.contains(['?', '？'])
    {
        return false;
    }
    let number = url.rsplit('/').next().unwrap_or_default();
    let numbers: BTreeSet<&str> = all(&NUMBER)
        .into_iter()
        .flat_map(|r| r.captures_iter(&own))
        .filter_map(|c| c.get(2).map(|m| m.as_str()))
        .collect();
    if numbers.iter().any(|n| *n != number) {
        return false;
    }
    let has = |card: &str, name: &str| {
        let name = name.trim_start_matches('@').to_lowercase();
        let found = |r: &Regex| {
            r.find_iter(&card.to_lowercase())
                .any(|m| m.as_str().trim_start_matches('@') == name)
        };
        all(&NAME).is_some_and(found)
    };
    let mut left = own.clone();
    let mut named = !numbers.is_empty() && others.iter().all(|o| !is_card_of(o, url));
    for name in all(&NAME).into_iter().flat_map(|r| r.find_iter(&own)) {
        let name = name.as_str();
        // "Post it": words of an order stand on many cards.
        if is_plain(name, Action::Comment) || !has(about, name) {
            continue;
        }
        left = left.replace(name, " ");
        named |= others.iter().all(|o| !has(o, name));
    }
    let left = all(&POINTS).map_or(left.clone(), |r| r.replace_all(&left, " ").into_owned());
    Action::Comment.asked_for(&left)
        && is_plain(&squeezed(&left), Action::Comment)
        && (named || others.is_empty())
}

/// Whether all that `card` asks is about merging, and it shows no words to post. What it says beside
/// that may well name a reply that is still open.
#[must_use]
pub fn only_merges(card: &str) -> bool {
    static ASKED: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[^。.！!？?；;\n]*[？?]"));
    static POSTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)发|评论|留言|回复|回答|贴|\b(?:post|send|comment|reply|answer|publish|release)")
    });
    let asked: Vec<&str> = all(&ASKED)
        .into_iter()
        .flat_map(|r| r.find_iter(card))
        .map(|m| m.as_str())
        .collect();
    let merges = |q: &&str| super::speaks_of_merging(q) && !matches(&POSTS, q);
    !asked.is_empty()
        && asked.iter().all(merges)
        && !card
            .lines()
            .any(|l| l.trim_start().starts_with(['>', '"', '“']))
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/app/pull/3";
    const TEXT: &str = "Yes, added: the list now says since when.";

    fn card(who: &str, n: u64) -> String {
        format!(
            "要在 acme/app#{n}（https://github.com/acme/app/pull/{n}）上用下面这段话回复 {who} 吗？\n\n拟发的评论：\n\"{TEXT}\""
        )
    }

    #[test]
    fn a_card_about_a_merge_has_nothing_to_post() {
        assert!(only_merges(&format!("合并 #3 和 #4？\n{URL}")));
        let beside = format!("现在合并 #17 和 #18 吗？\nJudith 在 #19 的问题还没回复。\n{URL}");
        assert!(only_merges(&beside));
        assert!(!only_merges(&card("Ana", 3)));
        assert!(!only_merges(&format!("合并 {URL} 并回复 Ana？")));
        assert!(!only_merges("要发布 v2 吗？"));
    }

    #[test]
    fn a_plain_yes_in_the_chat_is_enough() {
        let ana = about(&card("Ana", 3), URL, TEXT).unwrap();
        for words in [
            "给 Ana 的发吧",
            "发吧",
            "发给 Ana",
            "#3 那条发了吧",
            "post it",
            "Yes, post the one for Ana",
            "没问题，发吧",
            "看着不错，发吧",
            "就这么发",
            "嗯，回 Ana 的那条发吧",
            "回复 Ana 吧",
        ] {
            assert!(agrees_to(words, &ana, URL, &[]), "{words}");
        }
        for words in [
            "先不发",
            "给 Ben 的发吧",
            "给 Ana 的那条，把第一句去掉再发",
            "发了吗？",
            "#4 的发吧",
            "好",
            "> 发吧",
            "合并 #3",
            "Ana 发了",
            "有问题，先发给我",
            "没问题的话明天发",
            "发 PR",
            "把 PR 发出去",
        ] {
            assert!(!agrees_to(words, &ana, URL, &[]), "{words}");
        }
    }

    #[test]
    fn with_two_cards_open_it_must_say_which() {
        let ana = about(&card("Ana", 3), URL, TEXT).unwrap();
        let (ben, same) = (card("Ben", 4), card("Ben", 3));
        assert!(agrees_to("给 Ana 的发吧", &ana, URL, &[&ben]));
        assert!(agrees_to("#3 那条发吧", &ana, URL, &[&ben]));
        assert!(!agrees_to("#3 那条发吧", &ana, URL, &[&same]));
        assert!(!agrees_to("发吧", &ana, URL, &[&ben]));
    }

    #[test]
    fn a_card_that_shows_other_words_is_none() {
        assert_eq!(about(&card("Ana", 3), URL, "Something else"), None);
        assert_eq!(about(&card("Ana", 4), URL, TEXT), None);
    }
}
