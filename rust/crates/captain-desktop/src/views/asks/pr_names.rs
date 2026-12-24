//! A PR's address on a card becomes a link with its number and title. "Merge these 5 PRs?" over five
//! addresses did not say what would go in, and the fifth was cut off (real Claude, 12/25).

use super::card::Card;
use crate::views::captain::mention::Target;
use crate::views::captain::refs::link;

/// Whether `c` has an address that a name could stand for.
#[must_use]
pub fn wants(c: &Card) -> bool {
    let asked = c.asked.iter();
    let mut asked = asked.flat_map(|a| [&a.question, &a.context, &a.notes]);
    asked.any(|t| t.contains("/pull/")) || c.body.iter().any(|t| t.contains("/pull/"))
}

/// Puts the names into what an agent asks. What a permission runs stays as it is.
pub fn name(c: &mut Card, prs: &[Target]) {
    let Some(a) = &mut c.asked else {
        return;
    };
    for text in [&mut a.question, &mut a.context, &mut a.notes] {
        *text = named(text, prs);
    }
}

fn named(text: &str, prs: &[Target]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("https://") {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let end = from.find(|c: char| !(c.is_ascii_alphanumeric() || "-._~:/#".contains(c)));
        let (url, after) = from.split_at(end.unwrap_or(from.len()));
        // A full stop or colon after it belongs to the sentence.
        let bare = url.trim_end_matches(['.', ':', '/']);
        let plain = !out.ends_with(['(', '[', '"', '`']) && out.matches('`').count() % 2 == 0;
        match prs.iter().find(|p| plain && p.url == bare) {
            Some(p) => {
                let bracketed = out.ends_with('<') && after.starts_with('>');
                if bracketed {
                    out.pop();
                }
                out.push_str(&link(&p.label, &p.url));
                out.push_str(&url[bare.len()..]);
                rest = &after[usize::from(bracketed)..];
            }
            None => {
                out.push_str(url);
                rest = after;
            }
        }
    }
    out + rest
}

/// How many columns of `text` are the addresses of links, which nobody sees, and how many links.
#[must_use]
pub fn unseen(text: &str) -> (usize, usize) {
    let links = text.split("](").skip(1).filter_map(|s| s.split_once(')'));
    links.fold((0, 0), |(columns, n), (url, _)| {
        (columns + url.len() + 4, n + 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prs(of: &[(u32, &str)]) -> Vec<Target> {
        let items = of.iter().map(|(n, title)| {
            serde_json::json!({"taskId": "t_1", "ref": format!("https://github.com/o/r/pull/{n}"),
                "title": title, "createdAt": "2026-12-25"})
        });
        let listed = serde_json::json!({"items": items.collect::<Vec<_>>()});
        crate::views::captain::mention::prs(&listed, &crate::store::model::Data::default())
    }

    #[test]
    fn a_known_address_gets_its_title() {
        let prs = prs(&[(1, "Kits"), (11, "[wip] Hours")]);
        let url = "https://github.com/o/r/pull/1";
        let kits = "[#1 Kits](https://github.com/o/r/pull/1)";
        for (text, want) in [
            (format!("合并 {url} 吗？"), format!("合并 {kits} 吗？")),
            (format!("{url}、{url}."), format!("{kits}、{kits}.")),
            (format!("<{url}>"), kits.to_owned()),
            (
                format!("{url}1"),
                "[#11 \\[wip\\] Hours](https://github.com/o/r/pull/11)".to_owned(),
            ),
        ] {
            assert_eq!(named(&text, &prs), want);
        }
        for same in [
            format!("[mine]({url})"),
            format!("`gh pr view {url}`"),
            format!("{url}2"),
            format!("{url}/files"),
            "https://github.com/o/other/pull/1".to_owned(),
        ] {
            assert_eq!(named(&same, &prs), same);
        }
    }

    #[test]
    fn a_list_of_prs_is_not_cut() {
        use super::super::choices::read;
        let prs = prs(&[1, 2, 3, 4, 5].map(|n| (n, "desk: add what the shop needs to know")));
        let urls: Vec<&str> = prs.iter().map(|p| p.url.as_str()).collect();
        let text = format!("按这个顺序合并这 5 个 PR 吗？\n{}", urls.join(" 、"));
        let mut c = Card {
            asked: read(&text),
            ..crate::views::asks::card::card(&Default::default(), &Default::default())
        };
        assert!(wants(&c));
        name(&mut c, &prs);
        let asked = c.asked.unwrap();
        let (_, notes, cut) = asked.folded();
        assert!(!cut && notes.contains("[#5 desk"), "{notes}");
    }
}
