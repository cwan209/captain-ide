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

/// The lines of the new file that a patch shows, with their numbers.
fn new_side(patch: &str) -> Vec<(u32, &str)> {
    let mut at = None;
    let mut out = Vec::new();
    for l in patch.lines() {
        if let Some(header) = l.strip_prefix("@@ ") {
            at = hunk_starts(header).map(|(_, n)| n);
        } else if let Some(n) = at.as_mut()
            && let Some(text) = l.strip_prefix([' ', '+'])
        {
            out.push((*n, text));
            *n += 1;
        }
    }
    out
}

/// The line of the new patch to scroll to so that the text at line `top` of the old one is on top
/// again: found by it and the two lines after it, the nearest if there are several, else by its
/// number. `hidden`: the rows a scroll leaves free over its line for the sticky headers.
#[must_use]
pub fn same_place(old: &str, new: &str, top: u32, hidden: usize) -> Option<u32> {
    let (old, new) = (new_side(old), new_side(new));
    let from = old.partition_point(|(n, _)| *n < top);
    let here = &old[from..old.len().min(from + 3)];
    let at = new
        .windows(here.len().max(1))
        .enumerate()
        .filter(|(_, w)| w.iter().map(|l| l.1).eq(here.iter().map(|l| l.1)))
        .min_by_key(|(_, w)| w[0].0.abs_diff(top))
        .map_or_else(|| new.partition_point(|(n, _)| *n < top), |(i, _)| i);
    new.get((at + hidden).min(new.len().checked_sub(1)?))
        .map(|(n, _)| *n)
}

/// Where line `line` of the old patch is in the new one; `None` when it is gone.
#[must_use]
pub fn same_line(old: &str, new: &str, line: u32) -> Option<u32> {
    let now = new_side(new);
    let text = new_side(old).iter().find(|l| l.0 == line)?.1;
    same_place(old, new, line, 0)
        .filter(|n| now.contains(&(*n, text)))
        // Only the lines after it changed.
        .or_else(|| {
            let same = now.iter().filter(|l| l.1 == text).map(|l| l.0);
            same.min_by_key(|n| n.abs_diff(line))
        })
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
    fn the_text_being_read_is_found_where_it_moved_to() {
        let was = "@@ -0,0 +1,6 @@\n+a\n+b\n+c\n+d\n+e\n+f\n";
        let pushed = "@@ -0,0 +1,8 @@\n+x\n+y\n+a\n+b\n+c\n+d\n+e\n+f\n";
        assert_eq!(same_place(was, pushed, 3, 0), Some(5));
        assert_eq!(same_place(was, pushed, 3, 2), Some(7));
        assert_eq!(same_place(was, was, 3, 0), Some(3));
        assert_eq!(same_place(was, was, 5, 2), Some(6), "no line below it");
        let gone = "@@ -0,0 +1,2 @@\n+z\n+z\n";
        assert_eq!(same_place(was, gone, 3, 0), Some(2));
        assert_eq!(same_place(was, "@@ -1,2 +0,0 @@\n-a\n-b\n", 3, 0), None);
        // The same lines more than once: the nearest.
        let twice = "@@ -0,0 +1,7 @@\n+c\n+d\n+e\n+x\n+c\n+d\n+e\n";
        assert_eq!(same_place(was, twice, 3, 0), Some(1));
    }

    #[test]
    fn a_marked_line_is_followed_and_dropped_with_its_text() {
        let was = "@@ -0,0 +1,4 @@\n+a\n+b\n+c\n+d\n";
        let pushed = "@@ -0,0 +1,6 @@\n+x\n+y\n+a\n+b\n+c\n+d\n";
        assert_eq!(same_line(was, pushed, 2), Some(4));
        let next_changed = "@@ -0,0 +1,5 @@\n+x\n+a\n+b\n+z\n+d\n";
        assert_eq!(same_line(was, next_changed, 2), Some(3));
        let gone = "@@ -0,0 +1,3 @@\n+a\n+c\n+d\n";
        assert_eq!(same_line(was, gone, 2), None);
    }

    #[test]
    fn unscrolled_goes_to_the_first_change_and_scrolled_skips_the_headers() {
        let near_top = "@@ -1,3 +1,3 @@\n FROM a\n-RUN b\n+RUN c\n CMD d\n";
        assert_eq!(line_in_view(near_top, 1, 2, Some(2)), 2);
        assert_eq!(line_in_view(PATCH, 20, 2, Some(21)), 21);
        assert_eq!(line_in_view(PATCH, 49, 2, Some(21)), 51);
    }
}
