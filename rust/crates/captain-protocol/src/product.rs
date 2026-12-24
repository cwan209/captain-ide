//! The product's name. It was called Captain until 12/24 (Luke). What was written before stays in
//! the database, in Claude's transcripts and on GitHub: open cards, notes, messages. Code that looks
//! for the daemon's own words in such text reads it through [`renamed`], so it finds both.

use std::borrow::Cow;

const OLD: &str = "Captain";
const NEW: &str = "Quoll";

/// `text` with the old name of the product replaced, where it stands for the product: not in quotes
/// (a task's title), in backticks (a command) or in a path.
#[must_use]
pub fn renamed(text: &str) -> Cow<'_, str> {
    if !text.contains(OLD) && !text.contains("[captain]") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut quoted: Option<char> = None;
    let mut before = '\n';
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if quoted.is_none() {
            if let Some(after) = rest.strip_prefix("[captain]") {
                out.push_str("[capi]");
                (before, rest) = (']', after);
                continue;
            }
            if let Some(after) = rest.strip_prefix(OLD)
                && !in_a_word(before)
                && !after.starts_with(in_a_word)
            {
                out.push_str(NEW);
                (before, rest) = ('i', after);
                continue;
            }
        }
        quoted = match quoted {
            // An open quote never runs over a line: one lone `"` must not hide all that follows.
            Some(q) if c == q || c == '\n' => None,
            None if matches!(c, '"' | '`') => Some(c),
            same => same,
        };
        out.push(c);
        before = c;
        rest = &rest[c.len_utf8()..];
    }
    Cow::Owned(out)
}

/// Part of a word or a path, where the old name is something else's.
fn in_a_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '-')
}

#[cfg(test)]
mod tests {
    use super::renamed;

    #[test]
    fn the_product_is_renamed_and_nothing_else() {
        for (old, new) in [
            (
                "Captain could not start \"Fix Captain\": Captain's folder",
                "Quoll could not start \"Fix Captain\": Quoll's folder",
            ),
            ("[Captain] a [captain] b", "[Quoll] a [capi] b"),
            ("还没连上 Captain 后台", "还没连上 Quoll 后台"),
            (
                "run `git -C /w/Captain merge` in /w/Captain or Captain/x",
                "run `git -C /w/Captain merge` in /w/Captain or Captain/x",
            ),
            ("CaptainError, ElCaptain", "CaptainError, ElCaptain"),
            (
                "a lone \" here\nCaptain stopped",
                "a lone \" here\nQuoll stopped",
            ),
            ("Quoll stopped", "Quoll stopped"),
        ] {
            assert_eq!(renamed(old), new);
        }
    }
}
