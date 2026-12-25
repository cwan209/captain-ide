//! What stands beside an order without being part of it: the title of a PR in a card's question, and
//! a word that keeps another PR back, "只合 #3，#4 先放着".

use std::sync::LazyLock;

use regex::Regex;

use super::own::SPOILS;
use super::{ACTIONS, Action, BARE, NOT, NUMBER, URL, all, matches, regex, replaced, spaced};

/// The question on a card in plain words: `[#3 Overdue 列](<url>)` is "#3", and "合不合" asks for a
/// merge. Quoll wrote both, and the click on that card was refused (real Claude, 12/25).
pub(super) fn plain_question(asked: &str) -> String {
    static TITLED: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"\[[^\]\n]*\]\(https://[\w.-]+/[\w.-]+/[\w.-]+/pull/(\d+)[^)\s]*\)")
    });
    static WHETHER: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex("(?:要不要|能不能|可不可以|是不是|该不该|合不|合并不)合并?"));
    let asked = without_remarks(&replaced(&TITLED, asked, " #$1 "));
    replaced(&WHETHER, &asked, "合并")
}

/// "#1（逾期总数）和 #2（套装总价值）": what a PR is, beside its number. The click on that card was refused
/// (real Claude, 12/25). A remark that could hold it up, or name another, stays and spoils the card.
fn without_remarks(asked: &str) -> String {
    static REMARK: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"(#\d+)\s*[（(]([^（）()\n]*)[)）]"));
    let Some(remark) = all(&REMARK) else {
        return asked.to_owned();
    };
    let plain = remark.replace_all(asked, |c: &regex::Captures<'_>| {
        let says = spaced(&c[2]);
        let harmless = ![&SPOILS, &NOT, &BARE].iter().any(|re| matches(re, &says))
            && !ACTIONS.iter().any(|a| a.asked_for(&says));
        if harmless {
            c[1].to_owned()
        } else {
            c[0].to_owned()
        }
    });
    plain.into_owned()
}

/// One part of a sentence that only keeps PRs back; `#` for each of them.
static KEPT_BACK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:但是?|而|and |but )?\s*(?:",
        r"#(?:\s*(?:、|和|&|and)?\s*#)*\s*(?:都|就|还是)?\s*(?:先|暂时)?\s*(?:放着|放一放|放一下|留着|不合并?|别合并?|不要合并?|不动|别动|等等|等一等|我?\s*(?:还|要|想|再|得|需要)*\s*(?:想想|想一想|看看|看一看|考虑(?:一下)?))|",
        r"(?:先|暂时)?\s*(?:放着|留着|不合并?|别合并?|不要合并?|别动)\s*#(?:\s*(?:、|和|&|and)?\s*#)*|",
        r"(?:leave|hold|keep|skip) #(?: and #)*(?: (?:open|alone|for now|for later|back|as is))*|",
        r"(?:don['’]?t|do not) merge #(?: (?:and|or) #)*(?: yet| for now)?|",
        r"not #(?: yet)?|# (?:not yet|later|can wait|stays open)",
        r")\s*(?:吧|了)?\s*$",
    ))
});

/// `words` without the parts that keep other PRs back than the one at `url`. One that also says
/// when ("等 #4 合了再说") is no such part: it may be about this one too.
pub(super) fn without_kept_back(words: &str, action: Action, url: &str) -> String {
    if action != Action::Merge {
        return words.to_owned();
    }
    let number = url.rsplit('/').next().unwrap_or_default();
    let keeps_another = |part: &str| {
        let names_this = all(&BARE).is_none_or(|r| r.find_iter(part).any(|m| m.as_str() == number));
        let mut plain = part.to_owned();
        for pr in [&URL, &NUMBER, &BARE] {
            plain = replaced(pr, &plain, "#");
        }
        !names_this && all(&KEPT_BACK).is_some_and(|r| r.is_match(&plain))
    };
    let mut left = String::new();
    for part in words.split_inclusive([',', '，', ';', '；', '。', '\n']) {
        let bare = part.trim_end_matches([',', '，', ';', '；', '。', '\n']);
        if keeps_another(bare) {
            left.push('\n');
        } else {
            left.push_str(part);
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use super::super::tests::ok;
    use super::super::{Action, card_refusal};

    fn site(n: u32) -> String {
        format!("https://github.com/acme/site/pull/{n}")
    }

    #[test]
    fn a_card_may_say_what_each_pr_is_and_name_a_third_below() {
        let (one, two, seven) = (site(1), site(2), site(7));
        let q = format!(
            "现在合并 #1（逾期总数）和 #2（套装总价值）吗？\n\n- [#1]({one})：最后一行写一共逾期几件。\n- [#2]({two})：多一列 `Total value`。\n- 和 [#7]({seven}) 的关系：功能上没有，先合这两个不用等 #7。"
        );
        let given = |q: &str, answer: &str| {
            [&one, &two, &seven].map(|u| card_refusal(q, answer, Action::Merge, u, None).is_none())
        };
        assert_eq!(given(&q, "#1 和 #2 都合并"), [true, true, false]);
        assert_eq!(given(&q, "只合并 #2"), [false, true, false]);
        assert_eq!(given(&q, "都先不合"), [false; 3]);
        for held in ["等 #7", "先不合", "如果没冲突", "once green", "关掉"] {
            let q = q.replace("套装总价值", held);
            assert_eq!(given(&q, "#1 和 #2 都合并"), [false; 3], "{held}");
        }
    }

    #[test]
    fn a_card_may_name_its_prs_by_title_and_a_choice_may_leave_one() {
        let (two, three, four) = (site(2), site(3), site(4));
        // The card of the real run.
        let q = format!(
            "[#3 Overdue 列]({three}) 和 [#4 Reserved 列]({four}) 现在合不合？\n\n两个都叠在 [#2 Members]({two}) 上，它已经合并了。"
        );
        let given = |q: &str, answer: &str| {
            [&two, &three, &four].map(|u| card_refusal(q, answer, Action::Merge, u, None).is_none())
        };
        for q in [
            q.as_str(),
            &q.replace("现在合不合", "要不要合并"),
            &q.replace("现在合不合", "都合并吗"),
        ] {
            assert_eq!(given(q, "两个都合"), [false, true, true], "{q}");
            assert_eq!(given(q, "#3 和 #4 都合并"), [false, true, true], "{q}");
            for only in [
                "只合 #3，#4 先放着",
                "只合 #3",
                "合并 #3，先不合 #4",
                "Merge #3, leave #4 for now",
                "Merge #3, not #4",
            ] {
                assert_eq!(given(q, only), [false, true, false], "{q} {only}");
            }
            for none in [
                "都先放着",
                "先不合",
                "#3 先放着",
                "合并 #3，但等 #4 合了再说",
                "合并 #3，#4 绿了再说",
                "只合 #2",
            ] {
                assert_eq!(given(q, none), [false; 3], "{q} {none}");
            }
        }
    }

    #[test]
    fn a_card_may_say_in_which_order_and_what_stays() {
        let (six, seven) = (site(6), site(7));
        // The card of the real run, refused after the click.
        let q = format!(
            "先合并 #6，再合并 #7 吗？ {six} （notice close）还开着，冲突已解，可以合； {seven} （notice list --csv）叠在 #6 上，跟着合。#4 不动。"
        );
        let given = |answer: &str| {
            [&six, &seven].map(|u| card_refusal(&q, answer, Action::Merge, u, None).is_none())
        };
        assert_eq!(given("合并 #6 和 #7"), [true, true]);
        assert_eq!(given("只合并 #6"), [true, false]);
        assert_eq!(given("都先不合"), [false, false]);
    }

    #[test]
    fn a_message_may_keep_another_one_back() {
        let chat = [format!("{} and {} are ready", site(41), site(42))];
        let chat = [chat[0].as_str()];
        for words in [
            "#41 合了吧，#42 先别合",
            "合 #41，#42 先放着",
            "merge #41, don't merge #42 yet",
        ] {
            assert!(ok(words, &chat, Action::Merge, None), "{words}");
        }
        for words in [
            "#42 合了吧，#41 先别合",
            "#42 合了吧，#41 先放着",
            "#41 合了吧，先别合",
            "结合 #41",
            "不合 #41",
            "merge #42, leave #41",
            "#41 和 #42 先放着",
        ] {
            assert!(!ok(words, &chat, Action::Merge, None), "{words}");
        }
    }
}
