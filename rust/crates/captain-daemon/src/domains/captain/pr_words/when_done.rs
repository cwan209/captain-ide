//! "做完不用问我，直接合并": said with the wish, before there is a PR. Quoll promised it in the chat, and
//! then asked on a card (real Claude, 12/25). Such words hold for the one task they were said for
//! (Luke 12/25). Which task that is and whether its PR is ready is `service/pr_when_done.rs`; here is
//! only whether the words say it, in a sentence of their own that this file knows every word of.

use std::sync::LazyLock;

use regex::Regex;

use super::{Action, FILLER, all, matches, own_lines, regex, takes_back, without};

/// A pause: of a sentence, or a space between Chinese words.
static PAUSE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"[，,、。;；:：！!？?\n]+|\.(?:\s|$)|(?:\p{Han})(\s+)(?:\p{Han})"));
static DONE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:全部|都)?(?:[做写改弄搞修][完好]|完成|搞定)(?:了)?(?:之后|以后|后)?|",
        r"(?:验收|检查|测试|\bci\b)\s*(?:都|全)?(?:通过|过|变?绿|没问题)(?:了)?(?:之后|以后|后)?|",
        r"\b(?:when|once|as soon as|after)\s+(?:(?:it|that|this|(?:the|this) task|everything)(?:['’]s|\s+is)?\s+)?(?:all\s+)?(?:done|finished|ready|verified|checked|green)\b|",
        r"\b(?:when|once|as soon as|after)\s+(?:the\s+|its\s+)?(?:checks?|ci|tests?|verification)\s+(?:(?:all\s+)?pass(?:es)?|(?:is|are)\s+green)\b",
    ))
});
static MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)\bmerge\b|合并(?:掉|进去|进主分支)?|合了|合掉|合进去|合进主分支|合吧|合(?:$|\s)")
});
static NO_ASKING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:不用|不必|不需要|不要|别|无需|没必要)再?来?(?:问我|找我|等我|跟我说|经过我|我确认|我点头|确认)(?:了)?|",
        r"\b(?:(?:you\s+)?(?:don['’]?t|do not)\s+(?:need to\s+|have to\s+)?ask|no need to ask|without asking)(?:\s+me)?(?:\s+(?:again|first))?\b",
    ))
});
/// What else such a sentence may say.
static BESIDE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)自动|自己|然后|的话|就行|就好|可以|[就再了啊哈]|\b(?:yourself|automatically|directly|straight away|right away|then|too|and|its|into main)\b",
    )
});
/// Words that take something out or put something before, close behind the order.
static LIMITS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)除非|除了|但|不过|只有|如果|要是|例外|先|等|别|不|让我|给我|吗|\b(?:unless|but|except|if|only|until|wait|first|not|don['’]?t|before|show|let me)\b",
    )
});
/// Speaks of merging, or wants to see something first.
static ABOUT_MERGING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)合并|合[了掉吧进]|(?:别|不|先|再)合|给我看|让我看|我看看|我先看|我来看|我要看|等我|等一?下|看过再|先别|先停|停一?下|除非|",
        r"\bmerg(?:e|es|ed|ing)\b|\b(?:let me|show me|wait|hold|stop|until i|before you)\b",
    ))
});

/// How the words stand among the rest of the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenDone {
    /// They follow or precede a wish.
    WithWish,
    /// They are the whole message.
    Alone,
}

/// The message as its parts, each with the pause that ends it.
fn parts(text: &str) -> Vec<(String, String)> {
    let Some(pause) = all(&PAUSE) else {
        return Vec::new();
    };
    let (mut found, mut from) = (Vec::new(), 0);
    let mut at = 0;
    while let Some(c) = pause.captures_at(text, at) {
        let Some(m) = c.get(1).or_else(|| c.get(0)) else {
            break;
        };
        found.push((text[from..m.start()].to_owned(), m.as_str().to_owned()));
        from = m.end();
        at = m.end();
    }
    found.push((text[from..].to_owned(), String::new()));
    found.retain(|(part, _)| !part.trim().is_empty());
    found
}

/// Whether `part` holds nothing but the order and what goes with it.
fn is_of_the_order(part: &str) -> bool {
    let mut left = part.to_owned();
    for known in [&NO_ASKING, &DONE, &MERGE, &BESIDE, &FILLER] {
        left = without(known, &left);
    }
    left.trim().is_empty()
}

/// Whether the person says in `words` to merge what they wish for once it is done, without asking.
#[must_use]
pub fn merges_when_done(words: &str) -> Option<WhenDone> {
    let own = own_lines(words);
    let parts = parts(&own);
    let of_it: Vec<bool> = parts.iter().map(|(p, _)| is_of_the_order(p)).collect();
    let merge = (parts.iter().zip(&of_it)).position(|((p, _), of)| *of && matches(&MERGE, p))?;
    let first = (0..merge).rev().take_while(|i| of_it[*i]).last();
    let first = first.unwrap_or(merge);
    let last = (merge..parts.len()).take_while(|i| of_it[*i]).last()?;
    let order = &parts[first..=last];
    let asked = |(_, end): &(String, String)| end.contains(['?', '？']);
    if !order.iter().any(|(p, _)| matches(&DONE, p)) || order.iter().any(asked) {
        return None;
    }
    let (before, after) = (&parts[..first], &parts[last + 1..]);
    let goes_on = order
        .last()
        .is_some_and(|(_, end)| !end.contains(['。', '.', '!', '！', '\n']));
    let limited = goes_on && after.first().is_some_and(|(p, _)| matches(&LIMITS, p));
    let elsewhere = before
        .iter()
        .chain(after)
        .any(|(p, _)| matches(&ABOUT_MERGING, p));
    if limited || elsewhere {
        return None;
    }
    Some(if before.is_empty() && after.is_empty() {
        WhenDone::Alone
    } else {
        WhenDone::WithWish
    })
}

/// Whether `later`, said after such words, speaks of merging or of looking first, and is no order to
/// merge itself. Everything else the person says while the task runs is about something else.
#[must_use]
pub fn holds_up(later: &str) -> bool {
    matches(&ABOUT_MERGING, &own_lines(later))
        && merges_when_done(later).is_none()
        && takes_back(later, Action::Merge)
}

/// Whether `words` only say to go ahead with what was talked about just before.
#[must_use]
pub fn is_go_ahead(words: &str) -> bool {
    static GO: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(
            r"(?i)^(?:好的?|可以|行|嗯+|对|是的?|没问题|做吧|开始吧?|跑吧|直接跑|就这样|ok(?:ay)?|yes|yep|sure|go(?: ahead)?|do it|run it|sounds good|[\s，,。.!！吧啊的])+$",
        )
    });
    all(&GO).is_some_and(|r| r.is_match(words.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_is_a_sentence_of_its_own() {
        for words in [
            "给列表加个搜索框，做完不用问我，直接合并",
            "给列表加个搜索框。做完直接合并。",
            "给列表加个搜索框 做完直接合并",
            "做完后自动合并，不用再问我：把首页标题改成「你好」",
            "把标题改短一点。测试过了就合了吧，不用等我。颜色不要动",
            "Add a search box. When it's done, just merge it, no need to ask me.",
            "Add a search box; once the checks pass merge it without asking me",
            "Shorten the title, and merge it when it is done.",
        ] {
            assert_eq!(merges_when_done(words), Some(WhenDone::WithWish), "{words}");
        }
        for words in [
            "做完直接合并就行",
            "做完不用问我，直接合并",
            "Merge it once it's done.",
        ] {
            assert_eq!(merges_when_done(words), Some(WhenDone::Alone), "{words}");
        }
    }

    #[test]
    fn anything_unclear_is_none() {
        for words in [
            "加个搜索框",
            "加个搜索框，合并",
            "加个搜索框，做完告诉我",
            "加个搜索框，做完直接合并？",
            "加个搜索框，做完直接合并吗",
            "加个搜索框，做完先别合并",
            "加个搜索框，做完不要合并",
            "加个搜索框，做完直接合并，但先给我看一眼",
            "加个搜索框，做完直接合并，除非动到数据库",
            "加个搜索框和登录，搜索框做完直接合并",
            "加个搜索框，做完直接合并。登录那块合并前让我看看",
            "做完直接合并到 release 分支",
            "如果做完了就直接合并单元格",
            "> 做完直接合并\n这句话是什么意思",
            "做完 #3 直接合并 #4",
            "Add a search box. When it's done, merge it unless it touches the database.",
            "When it's done, can I merge it?",
            "When it's done, don't merge it",
            "Merge it when I say it's done",
        ] {
            assert_eq!(merges_when_done(words), None, "{words}");
        }
    }

    #[test]
    fn only_words_about_merging_or_looking_hold_it_up() {
        for words in [
            "先别合",
            "等我看过再说",
            "合并前让我看看",
            "停一下",
            "Wait, let me look first",
            "don't merge yet",
        ] {
            assert!(holds_up(words), "{words}");
        }
        for words in [
            "搜索框颜色不要太深",
            "现在进展怎么样？",
            "把 #1 合并了",
            "再加个登录页，做完直接合并",
            "谢谢",
        ] {
            assert!(!holds_up(words), "{words}");
        }
    }

    #[test]
    fn a_go_ahead_says_nothing_else() {
        for words in ["好", "可以，做吧", "OK, go ahead", "直接跑"] {
            assert!(is_go_ahead(words), "{words}");
        }
        for words in ["好，但是别动颜色", "加个登录页", ""] {
            assert!(!is_go_ahead(words), "{words}");
        }
    }
}
