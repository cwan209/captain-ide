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

/// Wants to be asked, to look or to agree first, sets a condition or a day, or wants to merge by
/// hand, all without a word that `ABOUT_MERGING` knows. Wrong here costs a card, the other way a merge.
static FIRST_ME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)问过?我|问一?下我|[跟和]我说|叫我|先(?:来)?(?:告诉|通知)我|我(?:来|要)?确认|经过?我|同意|前提|",
        r"我(?:想|要|会|得|先|再|来|自己|亲自)+(?:看|过|检查|审|测|试|review)(?:[一下过完看再后]|代码|$)|",
        r"我(?:想|要|会|来)*(?:自己|亲自)来?(?:合|$)|剩下的我来|",
        r"(?:不要?|别|不能|不许|不准|不想)(?:再|先|自动)*(?:合|进主|进\s*main|上线|上(?:$|了))|合(?:之|以)?前|",
        r"(?:先|就|都)(?:放|留)(?:着|一)|留着|等会儿?再|等等|晚点再|回头再|再(?:上线?|发布)|算了|改主意|反悔|",
        r"只要?开\s*(?:个\s*)?pr|pr\s*(?:开了?|给我)就|开(?:了|个)*\s*pr\s*(?:给我|就)|",
        r"点头|把一?下?关|(?:给我|出)\S{0,3}卡片|我(?:来)?(?:做)?决定|搁|不急|别急|叫上我|明天再|后天再|慢点|还没想好|^\s*这个不要了|^\s*(?:停|暂停|取消)(?:[吧。！!]|$)|^\s*(?:cancel|pause|never ?mind)(?: (?:it|that|this))?\s*(?:[.,!]|$)|",
        r"(?:让|给)\s*\S{1,12}\s*(?:先(?:看|过)|看[看一过]|过目|审|review)|",
        r"\b(?:needs? .{0,12}\bapprov(?:e|al)|my approval|sign off|run (?:it|this) by|my ok(?:ay)?|i(?:['’]ll| will|['’]d like to| want to) decide|park it|don['’]?t touch main|",
        r"(?:let|have) \w+ (?:review|look|check|approve)|keep (?:it|that|this|the prs?)(?: pr)?(?: as a)? (?:draft|open)|only on|",
        r"ask me|check with|not yet|changed my mind|second thoughts?|myself|unless|provided|as long as|",
        r"(?:tell me|let me know|review|look|see|check|try|test)\b.{0,20}\bfirst\s*(?:[.,;!]|$)|(?:only|just) open|",
        r"i(?:['’]ll|['’]d like to| will| want to| need to| would like to| wanna) (?:first )?(?:review|take a look|look|see|check|merge|land|try|test)|",
        r"i(?:['’]ve| have) (?:seen|reviewed|checked|looked|tried|tested)|before (?:it|you|merging|landing)|",
        r"(?:don['’]?t|do not|not) (?:ship|land|push) (?:it|this|that|yet)|leave (?:it|that|this|the prs?)(?: pr)? open)\b",
    ))
});
/// To be told afterwards, or asked when something is unclear, takes nothing back.
static AFTERWARDS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\blet me know (?:when|once) (?:it['’]s|it is|you['’]re) (?:done|live|merged|ready|finished|in)\b|(?:合并?[完好了]+(?:之后|以后|后)?|有(?:什么|任何)?(?:问题|疑问|不清楚的?))(?:再|就|随时|可以)*(?:来)?(?:问|告诉|通知|叫|[跟和])我(?:说)?(?:一声|一下)?",
    )
});
/// What introduces words that somebody else says, or that the wish is about: "加个选项，完成后自动合并".
static SAID_OF: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)选项|开关|设置项|写[着上道]|加上?一?[句行条]|规则|说\s*$|\b(?:option|setting|toggle|switch|rule|says?|said)\b",
    )
});

/// Whether `words` say that merging is not simply up to Quoll.
fn is_not_free(words: &str) -> bool {
    let left = without(&AFTERWARDS, &without(&NO_ASKING, words));
    matches(&ABOUT_MERGING, &left) || matches(&FIRST_ME, &left)
}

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
    let elsewhere = before.iter().chain(after).any(|(p, _)| is_not_free(p));
    let quoted = before.last().is_some_and(|(p, end)| {
        let ended = end.contains(['。', '.', '!', '！', '?', '？', ';', '；', '\n']);
        end.contains([':', '：']) || (!ended && matches(&SAID_OF, p))
    });
    if limited || elsewhere || quoted {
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
    is_not_free(&own_lines(later))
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

    #[test]
    fn it_is_held_up_in_other_words_too() {
        for words in [
            "先不要合",
            "还是先问我吧",
            "合之前给 Tom 看一下",
            "我想先看一遍代码",
            "我自己来合",
            "先放着别动",
            "只开 PR",
            "让 Tom 先看看",
            "取消",
            "ask me first",
            "I'd like to see it before it lands",
            "leave the PR open",
            "Tom needs to approve it",
            "cancel that",
        ] {
            assert!(holds_up(words), "{words}");
            let wish = format!("加个搜索框，做完直接合并。{words}");
            assert_eq!(merges_when_done(&wish), None, "{wish}");
        }
        for words in [
            "取消按钮放到右边",
            "列表用卡片样式",
            "让用户先选日期",
            "我看到有个错别字，改一下",
            "不用问我，直接做",
            "合完告诉我一声",
            "有问题再问我",
            "add a pause button",
            "it should look like the first page",
            "let me know when it's done",
        ] {
            assert!(!holds_up(words), "{words}");
            let wish = format!("加个搜索框，{words}。做完直接合并");
            assert_eq!(merges_when_done(&wish), Some(WhenDone::WithWish), "{wish}");
        }
    }

    #[test]
    fn a_condition_or_words_to_write_down_are_no_order() {
        for words in [
            "加个搜索框，做完直接合并，前提是我看过",
            "加个搜索框，做完直接合并。数据库的改动要问我",
            "加个搜索框，做完直接合并。周五之前不要上",
            "Add a search box. When it's done, merge it. Unless it touches the database.",
            "Add a search box. When it's done, merge it, provided Tom agrees",
            "加一个选项：完成后自动合并",
            "加个开关，验收通过后自动合并",
            "Tom 说，做完直接合并",
            "Add this line to the README: when it's done, merge it",
        ] {
            assert_eq!(merges_when_done(words), None, "{words}");
        }
        let words = "加个深色模式开关。做完直接合并";
        assert_eq!(merges_when_done(words), Some(WhenDone::WithWish));
    }
}
