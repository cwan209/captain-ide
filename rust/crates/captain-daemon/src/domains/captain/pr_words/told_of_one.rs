//! "#12 是改哪里的？" and its answer, between a list of PRs and "都合了吧". The answer named #7 too, and
//! only #12 of five PRs was merged (real Claude, 12/26).

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::several::prs_by_number;
use super::{Said, matches, own_lines, regex, urls};

/// Offers something for more than the one asked about: "all" may then be those.
static OFFERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)[?？]|[两俩]|都(?:可以|能|已|绿|过|通过|没)|\b(?:both|all|two)\b")
});

/// The number of the one PR that the person asks about in `message`.
fn asks_about(message: &str) -> Option<String> {
    static ASKS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)[?？]\s*$|吗\s*$|^\s*(?:what|which|why|who|how|where|is|does)\b")
    });
    let own = own_lines(message);
    let mut named = prs_by_number(&own).into_iter();
    let one = named.next().filter(|_| named.next().is_none())?;
    matches(&ASKS, own.trim()).then_some(one)
}

/// The PRs that each message before the order named, the newest first. An answer about one PR names
/// that one only, whatever it is compared with.
pub(super) fn named_in_turn(said: &Said<'_>) -> Vec<BTreeSet<String>> {
    let mut asked = None;
    let mut found = Vec::new();
    for text in &said.before {
        let mut prs = urls(text);
        if said.mine.contains(text) {
            asked = asks_about(text);
        } else if let Some(n) = &asked
            && !matches(&OFFERS, text)
        {
            let end = format!("/{n}");
            if prs.iter().any(|u| u.ends_with(&end)) {
                prs.retain(|u| u.ends_with(&end));
            }
        }
        found.push(prs);
    }
    found.reverse();
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Action, refusal};
    use super::*;

    #[test]
    fn a_question_about_one_leaves_the_list() {
        let site = |n: u32| format!("https://github.com/acme/site/pull/{n}");
        let given = |asked: &str, answer: &str| {
            let list = [1, 7, 11, 12, 13].map(site).join("\n");
            let said = Said {
                words: "都合了吧，有冲突你解决",
                before: vec![&list, asked, answer],
                mine: vec![asked],
                ..Said::default()
            };
            let yes = |n: &u32| refusal(&said, Action::Merge, &site(*n), None).is_none();
            [1, 7, 11, 12, 13]
                .into_iter()
                .filter(yes)
                .collect::<Vec<_>>()
        };
        let both = format!(
            "[#12]({}) 改接口文档，和 [#7]({}) 不是同一行。",
            site(12),
            site(7)
        );
        assert_eq!(given("#12 是改哪里的？", &both), [1, 7, 11, 12, 13]);
        // Nobody asked about one, or the answer offers the two.
        assert_eq!(given("谢谢", &both), [7, 12]);
        let offer = format!("{both}两个都能合。");
        assert_eq!(given("#12 是改哪里的？", &offer), [7, 12]);
        assert_eq!(given("#12 和 #7 改哪里？", &both), [7, 12]);
    }
}
