//! "合并 #66 和 #68，还是连 #67 一起合并？", with the choice "合并 #66 和 #68": a card that offers two orders.
//! The question names three PRs, and the click on two of them did nothing (real Claude, 12/26).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::several::{asked_sentence, prs_by_number};
use super::{Action, NUMBER, all, is_plain, regex, replaced};

static OR: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)[\s，,]*(?:还是说?|或者?|,\s*or\b|\bor\b)\s*"));
/// This half adds to the one before.
static WITH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)连(?:同|着)?|加上|带上|一起|一并|也|都|只|\b(?:also|with|together|only|too|as well|along)\b",
    )
});

/// "合并哪几个：#61 和 #63，还是连同 #53 和 #62？" asks the same, and its click did nothing either (real Claude,
/// 12/26).
static WHICH: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\s*(?:哪几?个|哪些|\bwhich(?: ones| prs)?)\s*[：:，,]\s*"));

/// `question` as it asks for what `answer` chose, when it offers several plain orders and the answer
/// names the PRs of one of them, neither more nor fewer. Anything else stays as it is.
pub(super) fn chosen(question: &str, answer: &str, action: Action) -> Option<String> {
    let sentence = asked_sentence(question)?;
    let asked = replaced(&WHICH, sentence, " ");
    let halves: Vec<&str> = all(&OR)?.split(&asked).collect();
    if halves.len() != 2 {
        return None;
    }
    let mut met = BTreeSet::new();
    let mut offered = Vec::new();
    for half in halves {
        let named = prs_by_number(half);
        let adds = all(&WITH)?.is_match(half);
        let order = replaced(&WITH, half, " ");
        if named.is_empty() || !is_plain(&order, action) {
            return None;
        }
        // "还是只合 #66" is not one more.
        let only = half.contains('只') || half.to_lowercase().contains("only");
        let these = if adds && !only {
            met.union(&named).cloned().collect()
        } else {
            named
        };
        met.extend(these.iter().cloned());
        offered.push(these);
    }
    let answered = prs_by_number(answer);
    if !action.asked_for(&asked) || !offered.contains(&answered) {
        return None;
    }
    let first = all(&NUMBER)?.find(&asked)?.start();
    let verb = asked.get(..first)?;
    let numbers: Vec<String> = answered.iter().map(|n| format!("#{n}")).collect();
    let one = format!("{verb}{}", numbers.join("、"));
    Some(question.replacen(sentence, &one, 1))
}

#[cfg(test)]
mod tests {
    use super::super::card_refusal;
    use super::*;

    #[test]
    fn a_click_on_one_of_two_orders_counts() {
        let site = |n: u32| format!("https://github.com/acme/site/pull/{n}");
        let given = |asked: &str, answer: &str| {
            let below = [66, 68, 67]
                .map(|n| format!("- {} ：a", site(n)))
                .join("\n");
            let q = format!("{asked}\n{below}\n- 如果有冲突，我先解决再合，不再另外问你。");
            let yes = |n: &u32| card_refusal(&q, answer, Action::Merge, &site(*n), None).is_none();
            [66, 67, 68].into_iter().filter(yes).collect::<Vec<_>>()
        };
        // The card of the real run.
        let q = "合并 #66 和 #68，还是连 #67 一起合并？";
        assert_eq!(given(q, "合并 #66 和 #68"), [66, 68]);
        assert_eq!(given(q, "合并 #66、#67 和 #68"), [66, 67, 68]);
        assert_eq!(given(q, "先都不合"), Vec::<u32>::new());
        assert_eq!(
            given("Merge #66 and #68, or also #67?", "Merge #66 and #68"),
            [66, 68]
        );
        assert_eq!(
            given("合并 #66、#67 和 #68，还是只合并 #66？", "合并 #66"),
            [66]
        );
        let which = "合并哪几个：#66 和 #68，还是连同 #67？";
        assert_eq!(given(which, "合并 #66 和 #68"), [66, 68]);
        assert_eq!(given(which, "合并 #66、#68 和 #67"), [66, 67, 68]);
        assert_eq!(given(which, "合并 #66"), Vec::<u32>::new());
        let which = "Merge which ones: #66 and #68, or also #67?";
        assert_eq!(given(which, "Merge #66 and #68"), [66, 68]);
        let close = "合并 #66 和 #68，还是关掉 #67？";
        assert_eq!(given(close, "合并 #66 和 #68"), [66, 68]);
        assert_eq!(given(close, "关掉 #67"), Vec::<u32>::new());
        for held in [
            "等 Rosa 点头后合并 #66 和 #68，还是连 #67 一起合并？",
            "合并 #66 和 #68，还是先等等？",
        ] {
            assert_eq!(given(held, "合并 #66 和 #68"), Vec::<u32>::new(), "{held}");
        }
    }
}
