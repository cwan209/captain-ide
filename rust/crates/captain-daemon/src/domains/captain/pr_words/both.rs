//! "Yes, post it. Merge #1": two orders in one message, the first the answer to what Quoll asked in
//! the chat. Each alone went through; together both were refused, and the person had two cards to
//! click (real Claude, 12/25).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Action, NOT, NUMBER, URL, all, is_plain, matches, own_lines, regex, squeezed};
use super::{agrees_to, spaced};
use crate::domains::trials::start::is_yes;

static END: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[。；;！!\n]|\.(?:\s|$)"));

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
            && is_plain(s, other)
    };
    let parts: Vec<&str> = end.split(words).filter(|s| !s.trim().is_empty()).collect();
    let left: Vec<&str> = parts.iter().copied().filter(|s| !is_other(s)).collect();
    if left.is_empty() || left.len() == parts.len() {
        words.to_owned()
    } else {
        left.join("\n")
    }
}

/// The one passage that `message` quotes, and what stands around it.
fn one_quote(message: &str) -> Option<(String, String)> {
    let (mut quotes, mut around, mut inside) = (Vec::<String>::new(), String::new(), false);
    for line in message.lines() {
        if let Some(l) = line.trim_start().strip_prefix('>') {
            if !inside {
                quotes.push(String::new());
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
    Some((quote.clone(), around))
}

/// Whether `words` are the yes to `message`, the last thing Quoll wrote before them: it quotes
/// `text`, all of it and nothing else, and its last question asks whether to post that on the PR at
/// `url`. `known`: every PR address in the chat; the number alone must not mean another one.
#[must_use]
pub fn agrees_in_chat(
    words: &str,
    message: &str,
    url: &str,
    text: &str,
    known: &BTreeSet<String>,
) -> bool {
    let Some((quote, around)) = one_quote(message) else {
        return false;
    };
    if squeezed(&quote) != squeezed(text) {
        return false;
    }
    let questions: Vec<&str> = around
        .split_inclusive(['。', '！', '？', '?', '\n'])
        .filter(|s| s.trim_end().ends_with(['?', '？']))
        .collect();
    let Some(last) = questions.last() else {
        return false;
    };
    let number = url.rsplit('/').next().unwrap_or_default();
    let named = |re: &'static LazyLock<Option<Regex>>| {
        let found = all(re).into_iter().flat_map(|r| r.captures_iter(last));
        found.filter_map(|c| c.get(2).map(|m| m.as_str()))
    };
    let here: BTreeSet<&str> = named(&NUMBER).chain(named(&URL)).collect();
    let same = known
        .iter()
        .filter(|u| u.rsplit('/').next() == Some(number));
    if !Action::Comment.asked_for(&spaced(last))
        || here != BTreeSet::from([number])
        || same.collect::<Vec<_>>() != [url]
    {
        return false;
    }
    let own = only_about(&own_lines(words), Action::Comment);
    let bare = own.trim().trim_end_matches(['.', '。', '!', '！']);
    // "Yes" to two questions says nothing certain about either.
    (questions.len() == 1 && is_yes(bare)) || agrees_to(&own, &around, url, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL2: &str = "https://github.com/acme/app/pull/2";
    const TEXT: &str =
        "Yes, it stays. One catch for your count: from #3 on\nthe column has two uses.";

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
    fn an_order_to_post_beside_it_is_no_part_of_the_merge() {
        let left = |words: &str, action| only_about(words, action);
        assert_eq!(left("可以，发。把 #1 合了", Action::Merge), "把 #1 合了");
        assert_eq!(left("可以，发。把 #1 合了", Action::Comment), "可以，发");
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
