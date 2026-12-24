//! The language the person set the desktop app to, for what agents write to them (Luke 12/24: the
//! app was in English and the agents went over to Chinese).

use std::path::Path;

use captain_adapters::ReplyLanguage;
use serde::Deserialize;

/// `desktop-language.json` in Captain's home, written by the app (`captain-desktop/src/ui/language.rs`).
#[derive(Deserialize)]
struct Saved {
    language: String,
    /// `en` or `zh`: what `system` came to on the person's Mac, which only the app can tell.
    shows: Option<String>,
}

/// `None`: the person never chose one (or only uses `capi`), so agents go by what they are written.
#[must_use]
pub fn app_language(home: &Path) -> Option<ReplyLanguage> {
    let raw = std::fs::read(home.join("desktop-language.json")).ok()?;
    let saved: Saved = serde_json::from_slice(&raw).ok()?;
    match (saved.language.as_str(), saved.shows.as_deref()) {
        ("english", _) | ("system", Some("en")) => Some(ReplyLanguage::En),
        ("chinese", _) | ("system", Some("zh")) => Some(ReplyLanguage::Zh),
        _ => None,
    }
}

/// The language to answer `text` in: the app's, else the text's own.
#[must_use]
pub fn answer_in(text: &str, reply: Option<ReplyLanguage>) -> ReplyLanguage {
    let chinese = || text.chars().filter(|c| is_han(*c)).take(2).count() == 2;
    reply.unwrap_or_else(|| {
        if chinese() {
            ReplyLanguage::Zh
        } else {
            ReplyLanguage::En
        }
    })
}

/// Haiku Captain wrote 5 of 7 notes between commands in English to a person writing Chinese, with
/// the rule in its system prompt (Mac mini 12/17, #201). The person's own message carries it again.
/// With a language chosen in the app every message does: Haiku also went by a CLAUDE.md that asks
/// for Chinese (12/24). A command of Claude Code's own would take it as an argument.
#[must_use]
pub fn language_nudge(text: &str, reply: Option<ReplyLanguage>) -> Option<&'static str> {
    if reply.is_some() && text.trim_start().starts_with('/') {
        return None;
    }
    match (reply, answer_in(text, reply)) {
        (None, ReplyLanguage::En) => None,
        (None, ReplyLanguage::Zh) => Some(
            "(Quoll: write every line of this turn in Chinese, the short notes between commands too. 这一轮所有文字都用中文。)",
        ),
        (Some(_), ReplyLanguage::En) => Some(
            "(Quoll: the person reads you in English: write every line of this turn in English, the short notes between commands too, unless they asked you in this chat to write to them in another language.)",
        ),
        (Some(_), ReplyLanguage::Zh) => Some(
            "(Quoll: the person reads you in Chinese: write every line of this turn in Chinese, the short notes between commands too, unless they asked you in this chat to write to them in another language. 用中文写。)",
        ),
    }
}

fn is_han(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x2FDF | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303B | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_app_wrote() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(app_language(home.path()), None);
        for (saved, want) in [
            (r#"{"language":"english"}"#, Some(ReplyLanguage::En)),
            (
                r#"{"language":"chinese","shows":"zh"}"#,
                Some(ReplyLanguage::Zh),
            ),
            (
                r#"{"language":"system","shows":"en"}"#,
                Some(ReplyLanguage::En),
            ),
            (
                r#"{"language":"system","shows":"zh"}"#,
                Some(ReplyLanguage::Zh),
            ),
            // Saved by an app from before `shows`.
            (r#"{"language":"system"}"#, None),
            ("{half", None),
        ] {
            std::fs::write(home.path().join("desktop-language.json"), saved).unwrap();
            assert_eq!(app_language(home.path()), want, "{saved}");
        }
    }

    #[test]
    fn the_nudge_never_goes_against_the_app() {
        let (en, zh) = (Some(ReplyLanguage::En), Some(ReplyLanguage::Zh));
        assert!(language_nudge("hello", None).is_none());
        assert!(language_nudge("a 中 b", None).is_none());
        assert!(language_nudge("你好", None).unwrap().contains("in Chinese"));
        for text in ["hello", "你好"] {
            assert!(language_nudge(text, en).unwrap().contains("in English"));
            assert!(language_nudge(text, zh).unwrap().contains("in Chinese"));
        }
        assert!(language_nudge("/compact", zh).is_none());
    }
}
