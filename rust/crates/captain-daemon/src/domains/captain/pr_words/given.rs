//! Which PR gets which order, when the person's words name several PRs or give several orders.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{ACTIONS, Action, BARE, NUMBER, PRAISE, URL, all, matches, regex, replaced};

/// What an order is made of, in the order it was said.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Verb(Action),
    /// A PR: its number, and whether it is the one asked about.
    Pr(String, bool),
    /// "it": the PR named before.
    It,
    /// "this one", or an "it" with nothing named before.
    Unclear,
    /// The sentence ends here, and a list of PRs with it.
    Stop,
    /// "41 ok" may be the end of an order or a word about 41.
    Fine,
}

fn order_parts(own: &str, url: &str) -> Vec<Part> {
    static IT: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"(?i)\bit\b|它"));
    static THIS: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"(?i)\b(?:this|that|them|both)\b|这个|那个"));
    static STOP: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"[.;!。；！\n]"));
    static FINE: LazyLock<Option<Regex>> =
        LazyLock::new(|| regex(r"(?i)\b(?:ok|okay|yes|yep)\b|好的"));
    let number = url.rsplit('/').next().unwrap_or_default();
    let mut found: Vec<(usize, usize, Part)> = Vec::new();
    let mut add = |re: &LazyLock<Option<Regex>>, part: &dyn Fn(&str) -> Part| {
        for m in all(re).into_iter().flat_map(|r| r.find_iter(own)) {
            // A number inside an address is part of it: the wider patterns come first.
            if !found.iter().any(|(a, b, _)| m.start() < *b && *a < m.end()) {
                found.push((m.start(), m.end(), part(m.as_str())));
            }
        }
    };
    let digits = |t: &str| {
        let at = t.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        t.get(at..).unwrap_or_default().to_owned()
    };
    add(&URL, &|t| Part::Pr(digits(t), t == url));
    let by_number = |t: &str| {
        let repo = t
            .split_once('#')
            .map(|(r, _)| r)
            .filter(|r| r.contains('/'));
        let here = repo.is_none_or(|r| url.contains(&format!("/{r}/pull/")));
        Part::Pr(digits(t), here && digits(t) == number)
    };
    add(&NUMBER, &by_number);
    add(&BARE, &by_number);
    add(&IT, &|_| Part::It);
    add(&THIS, &|_| Part::Unclear);
    add(&STOP, &|_| Part::Stop);
    add(&FINE, &|_| Part::Fine);
    for a in ACTIONS {
        add(a.verb(), &|_| Part::Verb(a));
    }
    found.sort_by_key(|(at, ..)| *at);
    let mut parts: Vec<Part> = Vec::new();
    let mut last = Part::Unclear;
    for (.., part) in found {
        if matches!(part, Part::Pr(..)) {
            last = part.clone();
        }
        parts.push(if part == Part::It { last.clone() } else { part });
    }
    parts
}

/// "把 42 和 41 都合并了": one list, and one verb right after it that is for all of it. Only with 都:
/// "把 42 和 41 合并" can also ask to make one of the two.
fn is_for_all(own: &str, action: Action) -> bool {
    static LIST: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)^[^#]*#(?:\s*(?:、|和|&|\band\b)\s*#)+\s*都\s*(?:给我|帮我|直接)?\s*([^#]+)$")
    });
    let mut text = own.to_owned();
    for pr in [&URL, &NUMBER, &BARE] {
        text = replaced(pr, &text, "#");
    }
    let rest = all(&LIST).and_then(|r| r.captures(&text)?.get(1));
    let verb = action.verb().as_ref();
    rest.zip(verb)
        .and_then(|(rest, verb)| verb.find(rest.as_str()))
        .is_some_and(|m| m.start() == 0)
}

/// Whether `own` gives `action` to the PR at `url` and to no other reading, when it names several
/// PRs or gives several orders. "42 合并，41 关掉" and "merge 42, 41 close" hold the same words in
/// the same order, so only verbs with their PRs right behind them count: "merge 42 and close 41".
pub(super) fn is_given_to(own: &str, action: Action, url: &str) -> bool {
    let parts = order_parts(own, url);
    let prs: BTreeSet<(&str, bool)> = parts
        .iter()
        .filter_map(|p| match p {
            Part::Pr(n, this) => Some((n.as_str(), *this)),
            _ => None,
        })
        .collect();
    let mixed = parts
        .iter()
        .any(|p| matches!(p, Part::Verb(a) if *a != action));
    if prs.is_empty() || (prs.len() == 1 && !mixed) {
        return true;
    }
    if !mixed && !parts.contains(&Part::Unclear) && is_for_all(own, action) {
        return prs.iter().any(|(_, this)| *this);
    }
    // Praise belongs to one of them, and may stand where a list goes on: "merge 42, 41 is ready".
    let after_first = parts
        .iter()
        .skip_while(|p| !matches!(p, Part::Pr(..)))
        .any(|p| *p == Part::Fine);
    let praised = prs.len() > 1 && (after_first || matches(&PRAISE, own));
    if praised || parts.contains(&Part::Unclear) {
        return false;
    }
    // Which verbs each PR got.
    let mut given: Vec<(Vec<Action>, Vec<bool>)> = Vec::new();
    let mut ended = false;
    for part in &parts {
        match part {
            Part::Verb(a) => {
                match given.last_mut() {
                    Some((verbs, prs)) if prs.is_empty() => verbs.push(*a),
                    _ => given.push((vec![*a], Vec::new())),
                }
                ended = false;
            }
            // "merge 42. 41": the second sentence orders nothing.
            Part::Pr(..) if ended && prs.len() > 1 => return false,
            Part::Pr(_, this) => match given.last_mut() {
                Some((_, prs)) => prs.push(*this),
                // "41 looks good, approve and merge": one PR, named first, gets every verb.
                None if prs.len() == 1 => {}
                None => return false,
            },
            Part::Stop => ended = true,
            Part::It | Part::Unclear | Part::Fine => {}
        }
    }
    let first = parts
        .iter()
        .find(|p| matches!(p, Part::Verb(_) | Part::Pr(..)));
    let named_first = matches!(first, Some(Part::Pr(..)));
    if !named_first && given.last().is_none_or(|(_, prs)| prs.is_empty()) {
        // "合了吧，41 关掉": the last verb has no PR, so 41 may be its own.
        return false;
    }
    let mine: Vec<Action> = given
        .iter()
        .filter(|(_, prs)| named_first || prs.contains(&true))
        .flat_map(|(verbs, _)| verbs.iter().copied())
        .collect();
    let both = mine.contains(&Action::Merge) && mine.contains(&Action::Close);
    mine.contains(&action) && !both
}

#[cfg(test)]
mod tests {
    use super::super::tests::{PR, ok};
    use super::*;

    #[test]
    fn each_of_several_prs_gets_its_own_order() {
        let chat = format!("{PR} and https://github.com/acme/site/pull/42 are ready");
        let one = format!("{PR} is ready");
        let given = |words: &str, action| ok(words, &[&chat], action, None);
        for (words, action) in [
            ("approve 41 and merge 42", Action::Approve),
            ("merge 41, 42", Action::Merge),
            ("merge 42 and 41", Action::Merge),
            ("merge 42 and close 41", Action::Close),
            ("合并 42，关掉 41", Action::Close),
            ("approve 41 and merge it", Action::Merge),
            ("approve and merge 41", Action::Merge),
            ("41 looks good, approve and merge it", Action::Merge),
            ("approve 42 and 41, merge 41", Action::Merge),
            ("ok, merge 42 and 41", Action::Merge),
            ("merge 42. close 41.", Action::Close),
            ("把 #42 和 #41 都合并了。", Action::Merge),
            ("41、42 都合了吧", Action::Merge),
            ("把 41 和 42 都关了", Action::Close),
        ] {
            assert!(given(words, action), "{words}");
        }
        for (words, action) in [
            ("42 合并，41 关掉", Action::Merge),
            ("42 和 41 都合并了", Action::Merge),
            ("把 42 和 41 合并", Action::Merge),
            ("把 42 和 43 都合并了", Action::Merge),
            ("把 42 和 41 都关了", Action::Merge),
            ("把 42 和 41 都合并了吗", Action::Merge),
            ("先别把 42 和 41 都合并了", Action::Merge),
            ("把 42 和 41 都合并到 40", Action::Merge),
            ("把 42 都合并了，41 关掉", Action::Merge),
            ("42 都好了，41 合并", Action::Merge),
            ("42 合并 41 关掉", Action::Merge),
            ("把 42 合了，41 关掉", Action::Merge),
            ("42 merge, 41 close", Action::Merge),
            ("merge 42, 41 close", Action::Merge),
            ("merge 42, 41 looks good", Action::Merge),
            ("42 合并，41 没问题", Action::Merge),
            ("merge 42, 41 is ready", Action::Merge),
            ("merge 42 and close 41", Action::Merge),
            ("42 关掉，41 批准", Action::Close),
            ("close 42, 41 is fine", Action::Close),
            ("approve 42, 41 merge", Action::Approve),
            ("close 42, 41 ok", Action::Close),
            ("merge 42. 41 ok", Action::Merge),
            ("merge 42，41 好的", Action::Merge),
            ("merge 42. 41", Action::Merge),
            ("close 42, 41approve", Action::Close),
            ("close 42 merge41", Action::Close),
            ("合了吧，41 关掉", Action::Merge),
            ("merge it and close 41", Action::Merge),
            ("merge this, close 41", Action::Merge),
            ("merge 41 and close it", Action::Merge),
            ("41 合并，关掉", Action::Merge),
        ] {
            assert!(!given(words, action), "{words}");
            assert!(!ok(words, &[&one], action, None), "{words}");
        }
        let (site, api) = (PR, "https://github.com/acme/api/pull/41");
        let words = format!("merge {api} and close {site}");
        assert!(!ok(&words, &[], Action::Merge, None) && ok(&words, &[], Action::Close, None));
        // A number the chat does not know is no word for the PR it does know.
        assert!(!ok("approve 42", &[&one], Action::Approve, None));
        assert!(!ok("merge 42 and close it", &[&one], Action::Close, None));
        // What a comment says about another PR is not an order for it.
        let words = "comment on 41: same as 42";
        assert!(ok(words, &[&chat], Action::Comment, Some("same as 42")));
    }
}
