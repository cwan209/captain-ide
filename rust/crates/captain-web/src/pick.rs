//! A click that says "this one" instead of working the page. `pick.js` finds the element; what it
//! says comes out of an untrusted page, so it is checked here like any other outside data.

use serde_json::Value;

/// Runs before the page's scripts, in a world they cannot reach.
pub const SCRIPT: &str = include_str!("pick.js");
/// The name of that world and of the way back to the app.
pub const NAME: &str = "quollPick";

const MAX_PATH: usize = 1000;
const MAX_TEXT: usize = 300;

/// The element the person clicked, and where in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    /// A CSS path to it.
    pub at: String,
    /// The point in it, in thousandths of its width and height.
    pub x: u32,
    pub y: u32,
    /// The beginning of its text on one line. Often empty: a picture has none.
    pub text: String,
}

impl Pick {
    /// `None` for anything but what `pick.js` sends.
    #[must_use]
    pub fn read(sent: &str) -> Option<Self> {
        let sent: Value = serde_json::from_str(sent).ok()?;
        let point = |name: &str| -> Option<u32> {
            let at = u32::try_from(sent[name].as_u64()?).ok()?;
            (at <= 1000).then_some(at)
        };
        let at = sent["at"].as_str()?;
        if at.is_empty() || at.encode_utf16().count() > MAX_PATH {
            return None;
        }
        Some(Self {
            at: at.to_owned(),
            x: point("x")?,
            y: point("y")?,
            text: sent["text"].as_str()?.chars().take(MAX_TEXT).collect(),
        })
    }
}

/// What switches it on or off in a page.
#[must_use]
pub fn switch(on: bool) -> String {
    format!("globalThis.quollPicking = {on}; dispatchEvent(new Event('quollpick')); null")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_is_read() {
        let sent = r##"{"at":"#home>h1","x":0,"y":1000,"text":"陶艺"}"##;
        let pick = Pick::read(sent).unwrap();
        assert_eq!((pick.at.as_str(), pick.x, pick.y), ("#home>h1", 0, 1000));
        assert_eq!(pick.text, "陶艺");
    }

    #[test]
    fn what_no_comment_could_hold_is_refused() {
        let long = format!(r#"{{"at":"{}","x":1,"y":1,"text":""}}"#, "a".repeat(1001));
        for bad in [
            "",
            "[]",
            r#"{"at":"","x":1,"y":1,"text":""}"#,
            r#"{"at":"p","x":1001,"y":1,"text":""}"#,
            r#"{"at":"p","x":-1,"y":1,"text":""}"#,
            r#"{"at":"p","x":0.5,"y":1,"text":""}"#,
            r#"{"at":"p","x":1,"y":1}"#,
            &long,
        ] {
            assert_eq!(Pick::read(bad), None, "{bad}");
        }
        let long = format!(r#"{{"at":"p","x":1,"y":1,"text":"{}"}}"#, "陶".repeat(900));
        assert_eq!(Pick::read(&long).unwrap().text.chars().count(), 300);
    }
}
