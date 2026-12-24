//! What the person's words look like when they are typed for them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::claude_code::strip_controls;

#[test]
fn a_pasted_log_keeps_its_words_and_loses_its_colours() {
    for (pasted, typed) in [
        ("\u{1b}[1;31merror\u{1b}[0m: no space", "error: no space"),
        ("\u{1b}]0;title\u{7}build\u{1b}[K ok", "build ok"),
        ("10%\r20%\r\ndone\n", "10%\n20%\ndone\n"),
        ("a\u{8}b\tc", "ab\tc"),
        // Nothing left over may end the paste early.
        ("a\u{1b}[201~b", "ab"),
        ("a\u{1b}\u{1b}[0m[201~b", "a[201~b"),
        ("\u{9b}201~x [31m stays", "201~x [31m stays"),
    ] {
        assert_eq!(strip_controls(pasted), typed, "{pasted:?}");
    }
}
