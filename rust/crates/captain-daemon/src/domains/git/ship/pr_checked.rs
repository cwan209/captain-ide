//! What the check found, as a part of a PR's text that stays the daemon's own. Agents reword a PR
//! with `gh pr edit`, though they are told not to, and write the whole text anew for one sentence.
//! That reads like a person's change, so the PR went on showing the check of older work, or none
//! at all (real Claude, 12/24, twice). Their words stay; this part is renewed among them.

use super::pr_refresh::digest;

/// Starts the part, before a digest of it.
const START: &str = "<!-- captain-checked ";
/// Missing in a text from before 12/25: the part went on to the end then.
const END: &str = "<!-- captain-checked-end -->";
const HEADING: &str = "## Verification\n";
const LAST_WORDS: &str = "Commits after it are not covered.";
const CRITERIA: &str = "<details><summary>Acceptance criteria</summary>";

/// The part as it stands in a PR.
pub(super) fn part(checked: &str) -> String {
    let checked = checked.trim();
    format!("{START}{} -->\n{checked}\n{END}", digest(checked))
}

/// `text`, with line ends of `\n`, with its part renewed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Renewed {
    Yes(String),
    /// Somebody changed what the check found: that stays too.
    Theirs,
    /// The text has no such part.
    Missing,
}

pub(super) fn renewed(text: &str, checked: &str) -> Renewed {
    let new = part(checked);
    if let Some((before, rest)) = text.split_once(START) {
        let Some((sum, found)) = rest.split_once("-->") else {
            return Renewed::Theirs;
        };
        let (found, after) = found.split_once(END).unwrap_or((found, ""));
        if sum.trim() != digest(found) {
            return Renewed::Theirs;
        }
        return Renewed::Yes(format!("{before}{new}{after}"));
    }
    // Without the comments, which GitHub does not show: who copies the text from the page has the
    // heading and the last sentence.
    let Some((before, rest)) = text.split_once(HEADING) else {
        return Renewed::Missing;
    };
    let Some((found, after)) = rest.split_once(LAST_WORDS) else {
        return Renewed::Theirs;
    };
    // Another section began before that sentence.
    if found.contains("\n## ") {
        return Renewed::Theirs;
    }
    let after = match after.trim_start().strip_prefix(CRITERIA) {
        Some(rest) => rest.split_once("</details>").map_or(after, |(_, a)| a),
        None => after,
    };
    Renewed::Yes(format!("{before}{new}{after}"))
}

/// The part below `text`.
pub(super) fn below(text: &str, checked: &str) -> String {
    format!("{}\n\n{}", text.trim_end(), part(checked))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "## Verification\n\nOld.\n\nChecked at abc. Commits after it are not covered.\n\n<details><summary>Acceptance criteria</summary>\n\nok\n\n</details>";

    #[test]
    fn the_part_is_renewed_among_the_words_of_others() {
        let new = part("New.");
        let all = |words: &str| Renewed::Yes(format!("Mine.\n\n{words}\n\nMore."));
        for was in [part(OLD), OLD.to_owned()] {
            let text = format!("Mine.\n\n{was}\n\nMore.");
            assert_eq!(renewed(&text, "New."), all(&new), "{text}");
        }
        let until_12_25 = format!("Mine.\n\n{START}{} -->\nOld.\n", digest("Old."));
        assert_eq!(
            renewed(&until_12_25, "New."),
            Renewed::Yes(format!("Mine.\n\n{new}"))
        );
    }

    #[test]
    fn what_somebody_wrote_there_stays() {
        assert_eq!(renewed("Mine.", "New."), Renewed::Missing);
        for theirs in [
            part(OLD).replace("Old", "Tried by hand"),
            "## Verification\n\nTried by hand.".to_owned(),
            format!("## Verification\n\nBy hand.\n\n## Notes\n\n{LAST_WORDS}"),
        ] {
            assert_eq!(renewed(&theirs, "New."), Renewed::Theirs, "{theirs}");
        }
    }
}
