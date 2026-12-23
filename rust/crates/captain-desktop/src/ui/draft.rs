//! Long texts still being written, kept in a file in Captain's home: quitting the app or switching
//! its language lost them (exploratory test 12/22). Shorter boxes are kept by `ui::kept`, which
//! does not outlive the app.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

struct Home(PathBuf);

impl Global for Home {}

/// Whose text it is.
#[derive(Debug, Clone, Copy)]
pub enum Writing {
    /// The message to Captain, as it would be sent, so that its quote and pictures come back the
    /// way a recalled message's do.
    Chat,
    /// The new-task page's description.
    NewTask,
}

impl Writing {
    fn file(self, cx: &App) -> Option<PathBuf> {
        let name = match self {
            Self::Chat => "desktop-chat-draft.json",
            Self::NewTask => "desktop-new-task-draft.json",
        };
        cx.try_global::<Home>().map(|h| h.0.join(name))
    }
}

/// Call before the first window opens. Without it (headless tests) nothing is read or written.
pub fn install(captain_home: &Path, cx: &mut App) {
    cx.set_global(Home(captain_home.to_owned()));
}

#[derive(Serialize, Deserialize)]
struct Saved {
    text: String,
}

/// What was left unsent; empty when there is none or the file cannot be read.
#[must_use]
pub fn load(of: Writing, cx: &App) -> String {
    of.file(cx)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map_or_else(String::new, |s| s.text)
}

/// Keeps the file up with the box; sending or emptying it removes the file.
#[derive(Debug)]
pub struct Draft {
    of: Writing,
    kept: String,
}

impl Draft {
    #[must_use]
    pub fn new(of: Writing) -> Self {
        Self {
            of,
            kept: String::new(),
        }
    }

    pub fn keep(&mut self, now: String, cx: &App) {
        // Moving the cursor asks too.
        if now == self.kept {
            return;
        }
        if let Some(f) = self.of.file(cx) {
            save(&f, &now);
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
