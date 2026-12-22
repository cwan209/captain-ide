//! Which line of the file on disk "open in editor" goes to. The diff knows both sides' numbers;
//! only the new side's lines exist on disk.

/// A hunk header's first old and new line numbers.
pub(super) fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    let side = |sign: char| {
        header
            .split_whitespace()
            .find_map(|w| w.strip_prefix(sign))
            .and_then(|c| c.split(',').next())
            .and_then(|c| c.parse().ok())
    };
    Some((side('-')?, side('+')?))
}

/// The first line of the new file that a patch shows: what is on top before any scrolling.
pub(super) fn first_line(patch: &str) -> u32 {
    patch
        .lines()
        .find_map(|l| l.strip_prefix("@@ "))
        .and_then(hunk_starts)
        .map_or(1, |(_, n)| n)
}

/// The new file's line that stands where line `old` of the old file was: the line it was replaced
/// by, else the one that now follows the deletion. `None` when the patch does not show `old`.
#[must_use]
pub fn new_line_for_old(patch: &str, old: u32) -> Option<u32> {
    let mut lines = patch.lines().peekable();
    // The next line number on each side; `None` before the first hunk.
    let mut at: Option<(u32, u32)> = None;
    while let Some(l) = lines.next() {
        if let Some(header) = l.strip_prefix("@@ ") {
            at = hunk_starts(header);
            continue;
        }
        let Some((o, n)) = at.as_mut() else { continue };
        match l.chars().next() {
            Some(' ') if *o == old => return Some((*n).max(1)),
            Some(' ') => (*o, *n) = (*o + 1, *n + 1),
            Some('+') => *n += 1,
            Some('-') => {
                // A run of deletions, then the additions that replace it, line for line.
                let first = *o;
                *o += 1;
                while lines.next_if(|l| l.starts_with('-')).is_some() {
                    *o += 1;
                }
                let mut added = 0;
                while lines.next_if(|l| l.starts_with('+')).is_some() {
                    added += 1;
                }
                if (first..*o).contains(&old) {
                    return Some((*n + (old - first).min(added)).max(1));
                }
                *n += added;
            }
            _ => {}
        }
    }
    None
}

/// The line in view when nothing is selected. `top`: the first line the list counts as visible,
/// which `hidden` rows of sticky headers cover once the diff is scrolled. Not scrolled yet, the
/// headers cover nothing and the first change is the better place.
#[must_use]
pub fn line_in_view(patch: &str, top: u32, hidden: u32, first_change: Option<u32>) -> u32 {
    let start = first_line(patch);
    match first_change {
        Some(f) if top <= start => f,
        Some(f) => f.max(top + hidden),
        None => top + hidden,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "--- a/f\n+++ b/f\n@@ -10,7 +20,6 @@ x\n ctx\n-old a\n-old b\n-old c\n+new a\n+new b\n ctx\n-gone\n ctx\n@@ -40,2 +49,3 @@\n+added\n ctx\n ctx\n";

    #[test]
    fn an_old_line_maps_to_where_it_is_now() {
        for (old, new) in [
            (10, Some(20)), // unchanged
            (11, Some(21)), // replaced, line for line
            (12, Some(22)),
            (13, Some(23)), // more deleted than added: what follows
            (14, Some(23)),
            (15, Some(24)), // only deleted
            (16, Some(24)),
            (40, Some(50)), // the next hunk
            (30, None),     // between hunks
        ] {
            assert_eq!(new_line_for_old(PATCH, old), new, "old {old}");
        }
        let emptied = "@@ -1,2 +0,0 @@\n-a\n-b\n";
        assert_eq!(new_line_for_old(emptied, 2), Some(1));
    }

    #[test]
    fn unscrolled_goes_to_the_first_change_and_scrolled_skips_the_headers() {
        let near_top = "@@ -1,3 +1,3 @@\n FROM a\n-RUN b\n+RUN c\n CMD d\n";
        assert_eq!(line_in_view(near_top, 1, 2, Some(2)), 2);
        assert_eq!(line_in_view(PATCH, 20, 2, Some(21)), 21);
        assert_eq!(line_in_view(PATCH, 49, 2, Some(21)), 51);
    }
}
