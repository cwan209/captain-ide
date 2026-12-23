//! Editing a page's body: the draft keeps the version it started from, so a save that crosses
//! someone else's edit (another agent, the TUI) is refused by the daemon and the text is kept.

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::model::{Page, Shown};
use crate::tf;
use crate::views::Call;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub slug: String,
    /// The page version the draft started from (`wiki.edit`'s `expectVersion`).
    pub version: u64,
    original: String,
    pub text: String,
}

/// How a save ended, for the view's notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// Saved: the draft now starts from this page.
    Ok,
    /// Someone saved first. The draft is kept; reload the page, then save again.
    Conflict,
    /// The daemon said no (e.g. a page you may not edit); the draft is kept.
    Refused(String),
}

impl Draft {
    #[must_use]
    pub fn of(page: &Page) -> Self {
        Self {
            id: page.summary.id.clone(),
            slug: page.summary.slug.clone(),
            version: page.summary.version,
            original: page.body.clone(),
            text: page.body.clone(),
        }
    }

    #[must_use]
    pub fn dirty(&self) -> bool {
        self.text != self.original
    }

    /// `None` when there is nothing to save.
    #[must_use]
    pub fn save_call(&self) -> Option<Call> {
        self.dirty().then(|| {
            Call::new(
                "wiki.edit",
                json!({"id": self.id, "expectVersion": self.version, "body": self.text}),
            )
        })
    }

    /// Puts `before` back after a save: refused like any save when someone has saved since.
    #[must_use]
    pub fn undo_call(&self, before: &str) -> Call {
        Call::new(
            "wiki.edit",
            json!({"id": self.id, "expectVersion": self.version, "body": before}),
        )
    }

    pub fn on_save(&mut self, reply: Result<Value, CaptainError>) -> Saved {
        let page = reply.and_then(|v| {
            serde_json::from_value::<Shown>(v).map_err(|e| {
                CaptainError::new(
                    ErrorCode::Validation,
                    tf!(
                        "wiki.edit 的结果读不懂：{e}",
                        "Could not read the wiki.edit result: {e}"
                    ),
                )
            })
        });
        match page {
            Ok(Shown { page, .. }) => {
                self.version = page.summary.version;
                self.original.clone_from(&page.body);
                Saved::Ok
            }
            Err(e) if e.code() == ErrorCode::Conflict => Saved::Conflict,
            Err(e) => Saved::Refused(crate::views::problem::reason(&e)),
        }
    }

    /// After a conflict: take the newer page's version and text as the base, keep the user's text.
    pub fn rebase(&mut self, newer: &Page) {
        self.version = newer.summary.version;
        self.original.clone_from(&newer.body);
    }

    /// The newer page's body differs from what the draft started with: the view shows both.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.original
    }
}
