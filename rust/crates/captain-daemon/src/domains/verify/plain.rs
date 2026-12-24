//! A command's output as a terminal would leave it standing, in plain words. A runner told to
//! colour its output does so in a pipe too, and a progress bar writes its line again and again:
//! the person, the worker and the verifier read "␛[32m✓␛[0m" and thirty bars in a row (12/24).

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

/// Colours and cursor moves; titles and links; the rest of the escapes.
static ESCAPES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-Z\\^-~]|[\x00-\x08\x0b\x0c\x0e-\x1f]",
    )
    .ok()
});

#[must_use]
pub fn plain(text: &str) -> String {
    let text = ESCAPES
        .as_ref()
        .map_or(Cow::Borrowed(text), |re| re.replace_all(text, ""));
    let last = |line: &str| {
        let line = line.trim_end_matches('\r');
        line.rsplit('\r').next().unwrap_or_default().to_owned()
    };
    text.split('\n').map(last).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn only_the_words_that_would_stand_there_are_left() {
        for (said, want) in [
            (
                "\x1b[32m✓\x1b[0m passes\n\ttab stays",
                "✓ passes\n\ttab stays",
            ),
            ("\x1b[38;2;1;2;3mred\x1b[m\x1b[2K\x1b[1A", "red"),
            (
                "\x1b]8;;https://a.b\x1b\\link\x1b]8;;\x07 [1/2]",
                "link [1/2]",
            ),
            ("\r1/30\r2/30\r3/30\ndone\r\n", "3/30\ndone\n"),
            ("\x1b(Bplain\x1b7\x08", "plain"),
            ("nothing [32m to do", "nothing [32m to do"),
        ] {
            assert_eq!(plain(said), want, "{said:?}");
        }
    }
}
