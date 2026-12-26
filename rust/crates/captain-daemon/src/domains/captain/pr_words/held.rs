//! "43 先别合", said before "其余的都合了吧": which PRs the person holds up.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::own::numbered;
use super::ranges::in_full;
use super::several::{HowMany, found, prs_by_number};
use super::{
    Action, BARE, NOT, PRAISE, Said, URL, is_plain, matches, once_passed, own_lines, regex, spaced,
    urls, without, without_solving,
};

/// The number of a point in a list: "4. ", "4) ", "4、", also in the middle of a line: "两件事，不要叠在
/// 一起：1) …；2) …" held up a #1 that they had never spoken of (real Claude, 12/26). "先别合：41、42" is
/// no list of points.
static POINT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?m)^[ \t]*\d+(?:[.)][ \t]|[、）．])|[：:；;。][ \t]*\d+(?:[.)][ \t]|[）．])")
});

/// "合不合？" asks whether; the 不 in it is no "not".
static WHETHER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        "合不合并?|要不要|能不能|可不可以|好不好|行不行|是不是|有没有|该不该|对不对|会不会|用不用",
    )
});

/// Words that keep a PR open and that [`NOT`] does not know: "#41 留着" and "Rosa 看过 #41 再说" held up
/// nothing (made-up sentences, 12/26). No "#41 还要改" or "#41 有问题": that is over once it is mended.
static KEPT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)留(?:[^言意神]|$)|除了|除外|例外|再说|明天|后天|下周|周[一二三四五六日末]|关(?:掉|了|吧)|作废|(?:我|他|她)自己|在看|发版|上线[之以]?后|",
        r"n['’]t\b|\b(?:close|drop|myself|want to (?:review|look|check|see|read|try|test)|skip|except|waits?|waiting|tomorrow|next week|(?:mon|tues|wednes|thurs|fri|satur|sun)day)\b",
    ))
});

/// How many messages back a "not yet" that names no PR may still be about one of the rest.
const LATELY: usize = 5;

/// Whether `message` orders the merge of the PR at `url` itself, or is the click that did.
fn orders(message: &str, url: &str) -> bool {
    let own: Vec<&str> = message
        .lines()
        .filter(|l| !l.starts_with("Answer to your question "))
        .collect();
    let own = own_lines(&own.join("\n"));
    let plain = once_passed(&own).unwrap_or_else(|| own.clone());
    let plain = without_solving(&plain, Action::Merge);
    let number = url.rsplit('/').next().unwrap_or_default();
    let named = urls(message).contains(url) || prs_by_number(&own).contains(number);
    named
        && prs_by_number(&own).iter().all(|n| n == number)
        && Action::Merge.asked_for(&spaced(&plain))
        && is_plain(&plain, Action::Merge)
}

/// Whether the person said "not yet" about `url` in `mine`, their messages before the order. "43 先别合"
/// and then "其余的都合了吧": 43 is open and named in the chat, and just what they do not mean
/// (exploratory TQ99, 12/24). An order that names 43 lifts it, and so does an answer to a card: "#7 想好了，
/// 合吧" and a click did not, and "都合了吧" left #7 out (real Claude, 12/26).
///
/// A number without `#` may be one of anything. Their first wish said "先给我看计划" and had a point
/// "4.", and so #4, opened an hour later, was "held up" (real Claude, 12/25). It is the PR's only when
/// the chat had named that before, or they speak of merging.
pub(super) fn is_held(how: HowMany, said: &Said<'_>, url: &str) -> bool {
    // "Those three" counts it.
    if matches!(how, HowMany::Count(_)) {
        return false;
    }
    let number = url.rsplit('/').next().unwrap_or_default();
    let named_before = |m: &str| {
        let at = said.before.iter().rposition(|b| *b == m);
        let earlier = said.before.iter().take(at.unwrap_or(said.before.len()));
        earlier.into_iter().any(|b| urls(b).contains(url))
    };
    let this = BTreeSet::from([url.to_owned()]);
    let whole = said;
    let since = said.mine.iter().rev().take_while(|m| !orders(m, url));
    since.enumerate().any(|(ago, said)| {
        // "Waiting 那个先放着" names it too.
        let m = in_full(&numbered(said, whole), &this);
        let m = m.as_str();
        let own = without(&PRAISE, &spaced(&without(&WHETHER, &own_lines(m))));
        if !matches(&NOT, &own) && !matches(&KEPT, &own) {
            return false;
        }
        // Also in what they quote or answer: "Merge <url>?" and "Leave it".
        let prs = urls(m);
        let rest = without(&POINT, &without(&URL, m));
        let numbers = found(&BARE, &rest);
        let merges = rest.contains('合') || rest.to_lowercase().contains("merge");
        if prs.is_empty() && numbers.is_empty() {
            return merges && ago < LATELY && matches!(how, HowMany::Rest(_));
        }
        prs.contains(url)
            || prs_by_number(&rest).contains(number)
            || (numbers.contains(number) && (merges || named_before(said)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_may_be_kept_open_in_other_words() {
        let url = "https://github.com/acme/app/pull/7";
        let ready = format!("PR 已开：{url}");
        let held = |mine: &str| {
            let said = Said {
                before: vec![&ready, mine],
                mine: vec![mine],
                titles: [(url.to_owned(), "Opening hours".to_owned())].into(),
                open: [url.to_owned()].into(),
                ..Said::default()
            };
            is_held(HowMany::All, &said, url)
        };
        for words in [
            "#7 留着",
            "#7 留给 Ines",
            "Rosa 看过 #7 再说",
            "#7 明天",
            "skip #7",
            "#7 waits for Rosa",
            "Opening hours 那个先放着",
            "close #7",
            "drop #7",
            "I want to review #7 first",
            "I haven't looked at #7",
            "Rosa 在看 #7",
            "#7 我自己来合",
            "#7 作废",
            "#7 要发版后才能进",
        ] {
            assert!(held(words), "{words}");
        }
        for words in ["#7 留言改短一点", "#7 还要改", "#8 留着", "#7 看过了"] {
            assert!(!held(words), "{words}");
        }
    }

    #[test]
    fn a_later_order_for_it_lifts_it() {
        let url = "https://github.com/acme/app/pull/7";
        let held = |mine: &[&str]| {
            let said = Said {
                mine: mine.to_vec(),
                ..Said::default()
            };
            is_held(HowMany::All, &said, url)
        };
        let card =
            |answer: &str| format!("Answer to your question a_1:\n> 合并 {url} 吗？\n{answer}");
        let wait = "#7 先别合，我再想想";
        assert!(held(&[wait]));
        assert!(!held(&[wait, "#7 想好了，合吧"]));
        assert!(!held(&[wait, "#7 绿了就合"]));
        assert!(!held(&[wait, "#7 合了吧，有冲突你解决"]));
        assert!(!held(&[wait, &card("合并"), "谢谢"]));
        for later in [
            "#7 要合吗？",
            "#8 合了吧",
            "合并 #7 和 #8 之前等等",
            "#7 合了会坏",
            "谢谢",
            &card("先不合"),
        ] {
            assert!(held(&[wait, later]), "{later}");
        }
        assert!(held(&["合并 #7", wait]));
    }
}
