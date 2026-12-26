//! "#49 绿了就合" in a new chat: the person never writes an address, and Quoll, which cannot ask git
//! for one, asked them for a link (real Claude, 12/26). The PRs the sources see know it.

use std::collections::BTreeSet;

use captain_core::Core;
use captain_protocol::{CaptainError, ErrorCode};

use super::pr_status::{pr_key_of, pr_status_of};

/// The repository's name if one is given, and the number: `49`, `#49`, `pr#49`, `app#49`.
fn short(input: &str) -> Option<(&str, &str)> {
    let s = input.trim();
    let (name, number) = s.rsplit_once('#').unwrap_or(("", s));
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let name = Some(name.trim()).filter(|n| !n.eq_ignore_ascii_case("pr"));
    let name = name.unwrap_or_default();
    (digits && !name.contains('/')).then_some((name, number))
}

/// The key `owner/repo#49` of what an agent calls a PR.
pub(super) fn key_of(c: &Core, input: &str) -> Result<String, CaptainError> {
    if let Some(key) = pr_key_of(input) {
        return Ok(key);
    }
    let no =
        |why: &str| CaptainError::new(ErrorCode::Validation, format!("not a PR: {input} ({why})"));
    let Some((name, number)) = short(input) else {
        return Err(no("want its number, owner/repo#12 or its URL"));
    };
    let mut seen = BTreeSet::new();
    for source in c.source_list()? {
        for (key, it) in c.source_items(&source.id)? {
            if pr_status_of(&it.snapshot).is_some() {
                seen.insert(key);
            }
        }
    }
    let repos: BTreeSet<&str> = seen
        .iter()
        .filter_map(|k| k.rsplit_once('#').map(|(repo, _)| repo))
        .filter(|r| {
            name.is_empty()
                || r.rsplit('/')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .collect();
    let with_it = repos.iter().map(|r| format!("{r}#{number}"));
    let known: Vec<String> = with_it.filter(|k| seen.contains(k)).collect();
    let all: Vec<&str> = repos.into_iter().collect();
    match (known.as_slice(), all.as_slice()) {
        ([one], _) => Ok(one.clone()),
        // Not seen yet, and there is one repository it can be in.
        ([], [repo]) => Ok(format!("{repo}#{number}")),
        ([], []) => Err(no(
            "no source has seen a PR there: want owner/repo#12 or its URL",
        )),
        ([], _) => Err(no(&format!("which repository? Seen: {}", all.join(", ")))),
        (several, _) => Err(no(&format!("which one? {}", several.join(", ")))),
    }
}
