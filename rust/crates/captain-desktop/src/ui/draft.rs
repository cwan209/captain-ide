//! Long texts still being written, kept in a file in Captain's home: quitting the app or switching
//! its language lost them (exploratory test 12/22). The other boxes share the file of `ui::kept`.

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
        in_home(name, cx)
    }
}

/// Where `name` is kept in Captain's home; `None` before `install`.
pub(super) fn in_home(name: &str, cx: &App) -> Option<PathBuf> {
    cx.try_global::<Home>().map(|h| h.0.join(name))
}

/// Replaces `file` in one step, so a crash while writing leaves the old one. Best effort: a
/// read-only home only costs the next start the text.
pub(super) fn write(file: &Path, value: &impl Serialize) {
    if let Ok(json) = serde_json::to_string(value) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

/// Call before the first window opens. Without it (headless tests) nothing is read or written.
pub fn install(captain_home: &Path, cx: &mut App) {
    cx.set_global(Home(captain_home.to_owned()));
    super::kept::load(cx);
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Saved {
    pub text: String,
    /// The new task starts without a plan to approve.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_plan: bool,
}

impl From<String> for Saved {
    fn from(text: String) -> Self {
        Self {
            text,
            no_plan: false,
        }
    }
}

/// What was left unsent; empty when there is none or the file cannot be read.
#[must_use]
pub fn load(of: Writing, cx: &App) -> Saved {
    of.file(cx)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Keeps the file up with the box; sending or emptying it removes the file.
#[derive(Debug)]
pub struct Draft {
    of: Writing,
    kept: Saved,
}

impl Draft {
    #[must_use]
    pub fn new(of: Writing) -> Self {
        Self {
            of,
            kept: Saved::default(),
        }
    }

    pub fn keep(&mut self, now: Saved, cx: &App) {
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

fn save(file: &Path, saved: &Saved) {
    if saved.text.trim().is_empty() {
        let _ = std::fs::remove_file(file);
    } else {
        write(file, saved);
    }
}
