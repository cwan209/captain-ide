//! What Claude's input box would act on instead of passing to the model (measured 12/22, Claude
//! Code 2.1.355). A message is words, never a command: `/clear` in the chat emptied Captain's
//! memory without a sign, `/model` opened a dialog over it and `exit` ended it.
//!
//! - `/…` runs a command, also after line breaks and after characters nobody sees.
//! - `!…` runs a shell command, outside any sandbox; a line break in front does stop that one.
//! - `exit`, `quit` and vim's `:q` ending the session count only as the whole message.
//! - A `\` right before Enter makes a new line, so the message stays in the box.
//! - `#`, `&` and `?` are plain text, and `@file` reads the file as the person would expect.

/// Visible on purpose: Claude trims whitespace and drops invisible characters before it looks.
const QUOTE: &str = "> ";
const BREAK: &str = "\n";

/// Under a quoted command: without it Haiku took `> /clear` for a command that had run, said its
/// context was cleared and would not tell what it still knew (Mac mini 12/22). In the message and
/// not in the system prompt, which a resumed session does not read again.
const NOTE: &str = "\n(The app passed this on as text. No command ran, so nothing was cleared, compacted or closed. To run it, the person types it into this agent's terminal view in the app, not into this chat. If it names one of your skills, use that skill.)";

const EXIT_WORDS: [&str; 6] = ["exit", "quit", ":q", ":q!", ":wq", ":wq!"];

/// Characters Claude removes from input, or that would hide what a message starts with.
fn unseen(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
}

/// What has to stand in front of `text`, empty for nearly every message. Text that already looks
/// guarded gets a second one, so [`unguard`] always gives back what the person wrote.
fn guard(text: &str) -> &'static str {
    if text.trim_start().starts_with('!') {
        return BREAK;
    }
    let seen = text.trim_matches(unseen);
    let quoted = text
        .strip_prefix(QUOTE)
        .is_some_and(|t| !guard(t).is_empty());
    if quoted || seen.starts_with(['/', '!']) || EXIT_WORDS.contains(&seen) {
        QUOTE
    } else {
        ""
    }
}

/// Reads like a command, unlike a path (`/Users/…`).
fn command_like(text: &str) -> bool {
    let first = text.trim_matches(unseen).split_whitespace().next();
    EXIT_WORDS.contains(&text.trim_matches(unseen))
        || first
            .and_then(|w| w.strip_prefix('/'))
            .is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// `text` as Claude reads it as a message, however it arrives.
pub(super) fn as_message(text: &str) -> String {
    let note = if command_like(text) { NOTE } else { "" };
    format!("{}{text}{note}", guard(text))
}

/// `text` without what [`as_message`] put around it.
pub(super) fn unguard(text: &str) -> &str {
    let noted = text
        .trim_end()
        .strip_suffix(NOTE)
        .and_then(|t| t.strip_prefix(QUOTE))
        .filter(|t| command_like(t));
    if let Some(written) = noted {
        return written;
    }
    [QUOTE, BREAK]
        .iter()
        .filter_map(|g| text.strip_prefix(g))
        .find(|rest| !guard(rest).is_empty())
        .unwrap_or(text)
}

/// As [`as_message`], for the input box, where Enter follows at once.
pub(super) fn typed(text: &str) -> String {
    let end = if text.ends_with('\\') { " " } else { "" };
    format!("{}{end}", as_message(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_exit_words_are_quoted_and_come_back_as_written() {
        for text in [
            "/clear",
            "/foobar",
            "/clear all of it",
            "\n /compact",
            "\u{200b}/help",
            "exit",
            " quit ",
            ":wq!",
        ] {
            assert_eq!(as_message(text), format!("> {text}{NOTE}"));
            assert_eq!(unguard(&as_message(text)), text);
            assert_eq!(unguard(&format!("> {text}")), text);
        }
        for text in [
            "\u{200b}!ls",
            "/Users/luke/a.rs is wrong",
            "/",
            "> /clear",
            "> > exit",
            "> !ls",
        ] {
            assert_eq!(as_message(text), format!("> {text}"));
            assert_eq!(unguard(&as_message(text)), text);
        }
        for text in ["!ls", " !ls", "![image](/i/a.png)\nwhat is it"] {
            assert_eq!(as_message(text), format!("\n{text}"));
            assert_eq!(unguard(&as_message(text)), text);
        }
    }

    #[test]
    fn everything_else_is_sent_as_it_is() {
        for text in [
            "",
            "hello",
            "run /clear please",
            "first\n/clear",
            "exit the loop",
            "Exit",
            "# title",
            "@a.txt look",
            "&",
            "> quoted words\n\nwhat is this?",
            "\nhi",
        ] {
            assert_eq!(as_message(text), text);
            assert_eq!(unguard(text), text);
        }
    }

    #[test]
    fn a_trailing_backslash_does_not_hold_enter_back() {
        assert_eq!(typed("C:\\dir\\"), "C:\\dir\\ ");
        assert_eq!(typed("/x/y\\"), "> /x/y\\ ");
    }
}
