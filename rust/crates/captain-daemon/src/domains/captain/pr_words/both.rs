//! "Yes, post it. Merge #1": two orders in one message, the first the answer to what Quoll asked in
//! the chat. Each alone went through; together both were refused, and the person had two cards to
//! click (real Claude, 12/25).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{
    Action, NOT, NUMBER, URL, all, is_plain, matches, own_lines, regex, squeezed, without,
};
use super::{agrees_to, spaced};
use crate::domains::trials::start::is_yes;

static END: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[。；;！!\n]|\.(?:\s|$)"));

/// Quoll offers to post without a question mark: "你同意的话我就发上去", "say so and I post it".
static OFFERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[你您].{0,12}(?:同意|点头|确认|说|回|觉得|看过|没问题|没意见|可以|定).{0,12}(?:就|再|我).{0,12}(?:发|回复|贴|评论)",
        r"|(?:说|回)(?:一?[声句])?\s?[“「\x22']?(?:发|好|行|可以|同意).{0,12}我.{0,6}(?:发|回复|贴|评论)",
        r"|\b(?:if you|once you|when you|say|your (?:ok|okay|yes|go-ahead))\b.{0,60}\b(?:post|send|reply)",
        r"|\b(?:post|send|reply)\b.{0,40}\b(?:if you|once you|when you|say|your (?:ok|okay|yes|go-ahead))\b"
    ))
});

static THEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)^\s*(?:然后|接着|再|and then|then)\s*[，,]?"));

/// `words` without the sentences that are nothing but an order to post (for a merge or a close) or
/// to merge (for a comment). A sentence that holds anything else stays, and so do words that hold
/// something up.
pub(super) fn only_about(words: &str, action: Action) -> String {
    let other = match action {
        Action::Merge | Action::Close => Action::Comment,
        Action::Comment => Action::Merge,
        Action::Approve | Action::Label => return words.to_owned(),
    };
    let Some(end) = all(&END) else {
        return words.to_owned();
    };
    let is_other = |s: &str| {
        let own = spaced(s);
        other.asked_for(&own)
            && !action.asked_for(&own)
            && !matches(&NOT, &own)
            && is_plain(&without(&THEN, s), other)
    };
    let parts: Vec<&str> = end.split(words).filter(|s| !s.trim().is_empty()).collect();
    let left: Vec<&str> = parts.iter().copied().filter(|s| !is_other(s)).collect();
    if left.is_empty() || left.len() == parts.len() {
        words.to_owned()
    } else {
        // "可以，发。然后把 #5 合了": what was to come first is said.
        without(&THEN, &left.join("\n"))
    }
}

/// The one passage that `message` quotes, what stands around it, and the lines that lead to it.
fn one_quote(message: &str) -> Option<(String, String, String)> {
    let (mut quotes, mut around, mut inside) = (Vec::<String>::new(), String::new(), false);
    let mut lead = String::new();
    for line in message.lines() {
        if let Some(l) = line.trim_start().strip_prefix('>') {
            if !inside {
                quotes.push(String::new());
                let before = around.trim_end();
                before[before.rfind("\n\n").unwrap_or(0)..].clone_into(&mut lead);
            }
            if let Some(q) = quotes.last_mut() {
                q.push_str(l);
                q.push('\n');
            }
            inside = true;
        } else {
            around.push_str(line);
            around.push('\n');
            inside = false;
        }
    }
    let [quote] = quotes.as_slice() else {
        return None;
    };
    Some((quote.clone(), around, lead))
}

/// Whether `message` offers to post something, without a question mark.
#[must_use]
pub fn offers(message: &str) -> bool {
    matches(&OFFERS, message)
}

/// Whether `message`, which Quoll wrote between a draft for the PR at `url` and the person's `words`,
/// leaves it plain that they mean the draft: news of something else, or one more offer to post it.
/// "嗯，就这么发吧" was refused since the news of a finished task had come in between (real Claude,
/// 12/26). A mere "yes" may be for the news.
#[must_use]
pub fn is_aside(message: &str, words: &str, url: &str) -> bool {
    let shows = message.lines().any(|l| l.trim_start().starts_with('>'));
    let own = only_about(&own_lines(words), Action::Comment);
    if shows || message.contains(['?', '？']) || !Action::Comment.asked_for(&spaced(&own)) {
        return false;
    }
    let ours = url.rsplit('/').next().unwrap_or_default();
    numbers(message).contains(ours) == offers(message)
}

/// The numbers of the PRs that `text` names.
pub(super) fn numbers(text: &str) -> BTreeSet<&str> {
    [&NUMBER, &URL]
        .into_iter()
        .filter_map(|re| all(re))
        .flat_map(|re| re.captures_iter(text))
        .filter_map(|c| c.get(2).map(|m| m.as_str()))
        .collect()
}

/// Whether `words` are the yes to `message`, the last thing Quoll wrote before them: it quotes
/// `text`, all of it and nothing else, and it is clear that this is for the PR at `url`. An order to
/// post is enough then; a mere "yes" needs that Quoll asked or offered just that. `known`: every PR
/// address in the chat; the number alone must not mean another one.
#[must_use]
pub fn agrees_in_chat(
    words: &str,
    message: &str,
    url: &str,
    text: &str,
    known: &BTreeSet<String>,
) -> bool {
    let Some((quote, around, lead)) = one_quote(message) else {
        return false;
    };
    if squeezed(&quote) != squeezed(text) {
        return false;
    }
    let own = only_about(&own_lines(words), Action::Comment);
    let is_question = |s: &str| s.trim_end().ends_with(['?', '？']);
    let to_answer: Vec<&str> = around
        .split_inclusive(['。', '！', '？', '?', '\n'])
        .filter(|s| is_question(s) || matches(&OFFERS, s))
        .collect();
    let posts = |s: &&&str| matches(&OFFERS, s) || Action::Comment.asked_for(&spaced(s));
    let offer = to_answer.last().filter(posts);
    // Told of a colleague's comment, Quoll named the PR above the draft and closed with "你同意的话我就
    // 发上去": "发吧" was refused (real Claude, 12/26).
    let number = url.rsplit('/').next().unwrap_or_default();
    let places = [offer.copied().unwrap_or_default(), &own, &lead, &around];
    let here = places.into_iter().map(numbers).find(|n| !n.is_empty());
    let same = known
        .iter()
        .filter(|u| u.rsplit('/').next() == Some(number));
    if here != Some(BTreeSet::from([number])) || same.collect::<Vec<_>>() != [url] {
        return false;
    }
    let bare = own.trim().trim_end_matches(['.', '。', '!', '！']);
    // "Yes" to two questions says nothing certain about either.
    (offer.is_some() && to_answer.len() == 1 && is_yes(bare)) || agrees_to(&own, &around, url, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL2: &str = "https://github.com/acme/app/pull/2";
    const TEXT: &str =
        "Yes, it stays. One catch for your count: from #3 on\nthe column has two uses.";

    #[test]
    fn news_between_a_draft_and_the_order_to_post_it_changes_nothing() {
        let news = "[导出 CSV] 做完了，#3 的检查也过了。";
        assert!(is_aside(news, "嗯，就这么发吧", URL2));
        assert!(is_aside(
            "#3 过了。Mira 那条你说一声“发”，我就评论到 #2 上。",
            "发吧",
            URL2
        ));
        for (message, words) in [
            (news, "好"),
            (news, "嗯"),
            ("要合并 #3 吗？", "发吧"),
            ("#2 又有新提交。", "发吧"),
            ("#3 过了。你同意我就回复 Ana。", "发吧"),
            ("改了一句：\n\n> Yes.", "发吧"),
        ] {
            assert!(!is_aside(message, words, URL2), "{message} {words}");
        }
    }

    #[test]
    fn a_yes_in_the_chat_posts_what_quoll_showed_right_before() {
        let known = BTreeSet::from([URL2.to_owned(), URL2.replace("/2", "/1")]);
        let ask = |end: &str| {
            let quote = TEXT.replace('\n', "\n> ");
            format!(
                "Tom 的意见已在改。\n\n给 Mira 的回复草稿：\n\n> {quote}\n\n意思是：记录会保留。\n\n#1 的检查已通过。\n\n{end}"
            )
        };
        let one = ask("要我把这段英文原样回复到 PR #2 Mira 的评论吗？");
        let yes = |words: &str, message: &str| agrees_in_chat(words, message, URL2, TEXT, &known);
        for words in [
            "可以，发。把 #1 合了",
            "发吧",
            "可以",
            "给 Mira 的发吧",
            "好的。",
        ] {
            assert!(yes(words, &one), "{words}");
        }
        for words in [
            "先不发",
            "可以吗？",
            "把 #1 合了",
            "可以，但第一句去掉",
            "发 #1 的",
        ] {
            assert!(!yes(words, &one), "{words}");
        }
        let two = ask("#1 要现在合吗？\n要我把这段回复到 #2 吗？");
        assert!(yes("发吧", &two) && !yes("可以", &two));
        assert!(!yes("发吧", &ask("要我把这段回复到 #1 吗？")));
        assert!(!yes("可以", &ask("#2 现在合吗？")));
        assert!(!agrees_in_chat(
            "发吧",
            &one,
            URL2,
            "Yes, it stays.",
            &known
        ));
        let other = BTreeSet::from([URL2.to_owned(), URL2.replace("app", "site")]);
        assert!(!agrees_in_chat("发吧", &one, URL2, TEXT, &other));
    }

    #[test]
    fn an_offer_without_a_question_mark_is_one() {
        let known = BTreeSet::from([URL2.to_owned(), URL2.replace("/2", "/1")]);
        let quote = TEXT.replace('\n', "\n> ");
        let said = |lead: &str, end: &str| format!("{lead}\n\n> {quote}\n\n{end}");
        let yes = |words: &str, message: &str| agrees_in_chat(words, message, URL2, TEXT, &known);
        let lead =
            "Mira 在 [#2](https://github.com/acme/app/pull/2) 问记录会不会删。我拟了一段回复：";
        for end in [
            "你同意的话我就发上去。",
            "等你点头我再发。",
            "说“发”我就发上去。",
            "Say so and I post it.",
            "I post it once you agree.",
        ] {
            for words in ["发吧", "可以", "可以，发"] {
                assert!(yes(words, &said(lead, end)), "{words}: {end}");
            }
            assert!(!yes("先不发", &said(lead, end)));
            assert!(!yes("发吧", &said(&lead.replace('2', "1"), end)), "{end}");
        }
        // Nothing was offered: only an order to post is clear.
        let plain = said(lead, "记录会保留。");
        assert!(yes("发吧", &plain) && !yes("可以", &plain));
        // Another PR beside it does no harm, but the draft must say whose it is.
        let end = "#1 的检查已通过。\n\n你同意的话我就发上去。";
        assert!(yes("发吧", &said(lead, end)));
        let whose = said("#2 有新评论，我拟了一段回复。\n\n草稿：", end);
        assert!(!yes("发吧", &whose) && yes("#2 的发吧", &whose));
        let two = said(lead, "你同意的话我就发上去。#1 要现在合吗？");
        assert!(yes("发吧", &two) && !yes("可以", &two));
    }

    #[test]
    fn an_order_to_post_beside_it_is_no_part_of_the_merge() {
        let left = |words: &str, action| only_about(words, action);
        assert_eq!(left("可以，发。把 #1 合了", Action::Merge), "把 #1 合了");
        assert_eq!(left("可以，发。把 #1 合了", Action::Comment), "可以，发");
        let then = "可以，发。然后把 #1 合了";
        assert_eq!(left(then, Action::Merge).trim(), "把 #1 合了");
        assert_eq!(left(then, Action::Comment), "可以，发");
        for words in [
            "先不发。把 #1 合了",
            "发完再说。把 #1 合了",
            "把 #1 合了",
            "发吧",
        ] {
            assert_eq!(left(words, Action::Merge), words);
        }
    }
}
