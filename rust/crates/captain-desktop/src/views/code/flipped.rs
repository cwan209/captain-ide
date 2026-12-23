//! Characters nobody sees that change the order text is shown in: with them a line can read
//! differently from what the computer runs ("Trojan Source").

/// Embeddings, overrides and isolates. The plain left/right marks stay out: Arabic and Hebrew
/// text uses them and they move nothing but punctuation.
const fn flips(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The first line of a file with such a character.
#[must_use]
pub fn in_text(text: &str) -> Option<usize> {
    if !may(text) {
        return None;
    }
    text.lines().position(|l| l.contains(flips)).map(|i| i + 1)
}

/// The same in the new side of one file's patch. A line that was taken out harms nobody.
#[must_use]
pub fn in_patch(patch: &str) -> Option<usize> {
    if !may(patch) {
        return None;
    }
    let mut line = None;
    for l in patch.lines() {
        if let Some(rest) = l.strip_prefix("@@ ") {
            line = rest
                .split_once('+')
                .and_then(|(_, r)| r.split([',', ' ']).next()?.parse::<usize>().ok());
        } else if let Some(n) = line.as_mut()
            && l.starts_with(['+', ' '])
        {
            if l.contains(flips) {
                return Some(*n);
            }
            *n += 1;
        }
    }
    None
}

/// Asked at each draw: all of them start with this byte, which most code has nowhere.
fn may(text: &str) -> bool {
    text.as_bytes().contains(&0xe2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_first_line_that_reads_differently() {
        assert_eq!(in_text("a\nif \u{202e}evil\nb\u{2066}"), Some(2));
        assert_eq!(in_text("a — “b”\n\u{200f}שלום\n中文"), None);
    }

    #[test]
    fn a_patch_counts_the_lines_of_the_new_file() {
        let patch = |last: &str| {
            format!(
                "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -9,3 +9,3 @@ f\u{202e}\n c\n-\u{202e}d\n{last}\n"
            )
        };
        assert_eq!(in_patch(&patch("+\u{202e}e")), Some(10));
        assert_eq!(in_patch(&patch("+e")), None, "only the old side has one");
    }
}
