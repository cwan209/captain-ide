//! The message being written to Captain, kept in `<captain home>/desktop-chat-draft.json`: quitting
//! the app or switching its language lost it (exploratory test 12/22). Kept as it would be sent, so
//! its quote and pictures come back the way a recalled message's do.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

struct File(PathBuf);

impl Global for File {}

/// Call before the first window opens. Without it (headless tests) nothing is read or written.
pub fn install(captain_home: &Path, cx: &mut App) {
    cx.set_global(File(captain_home.join("desktop-chat-draft.json")));
}

#[derive(Serialize, Deserialize)]
struct Saved {
    text: String,
}

/// What was left unsent; empty when there is none or the file cannot be read.
#[must_use]
pub fn load(cx: &App) -> String {
    cx.try_global::<File>()
        .and_then(|f| std::fs::read_to_string(&f.0).ok())
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map_or_else(String::new, |s| s.text)
}

/// Keeps the file up with the box; sending or emptying it removes the file.
#[derive(Debug, Default)]
pub struct Draft {
    kept: String,
}

impl Draft {
    pub fn keep(&mut self, now: String, cx: &App) {
        // Moving the cursor asks too.
        if now == self.kept {
            return;
        }
        if let Some(f) = cx.try_global::<File>() {
            save(&f.0, &now);
        }
        self.kept = now;
    }
}

/// Best effort: a read-only home only costs the next start the draft.
fn save(file: &Path, text: &str) {
    if text.trim().is_empty() {
        let _ = std::fs::remove_file(file);
        return;
    }
    let saved = Saved {
        text: text.to_owned(),
    };
    if let Ok(json) = serde_json::to_string(&saved) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}
