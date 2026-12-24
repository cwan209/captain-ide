//! The code tab while an agent works. Captain hears of a commit when the agent's turn ends, and of
//! an edit never, so a long turn left the open page on what it was at the start (12/23).

use std::time::Duration;

use gpui_kit::App;
use gpui_kit::prelude::*;

use super::changed::{Line, lines};
use super::model::Row;
use super::notes::Notes;
use super::view::CodeView;
use crate::app::nav;
use crate::store::model::Data;
use crate::views::task::menu::subtree_live_runs;

/// How often the list is asked for again while someone looks at it and an agent works.
pub const WORKING_RELOAD: Duration = Duration::from_secs(5);

/// Looks for which a selection keeps the open file as it is: long enough to copy it, not so long
/// that a forgotten one leaves an old file on screen.
const HELD: u8 = 12;

/// Whether an agent is in a turn on `task` or on something under it.
fn working(d: &Data, task: &str) -> bool {
    d.node(task)
        .is_some_and(|n| subtree_live_runs(d, n).iter().any(|r| r.at_work()))
}

/// How closely the page that holds the code follows the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch {
    /// Another page or tab is up: nothing is read. Up to eight task pages are kept, each with one.
    Away,
    /// Only the number of changed files shows.
    Count,
    /// The code itself is on screen.
    Open,
}

impl CodeView {
    /// Files change without any event: whoever comes to the code wants today's list.
    pub fn watch(&mut self, watch: Watch, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.watch, watch);
        if before == Watch::Away {
            self.notes().clone().update(cx, Notes::fetch);
        }
        if watch == Watch::Open || (watch == Watch::Count && before == Watch::Away) {
            self.refresh(true, cx);
        }
    }

    /// What this node changed: `None` until its first list is here. Unmerged subtasks count, they
    /// have rows too.
    #[must_use]
    pub fn changes(&self) -> Option<usize> {
        if self.reading() {
            return None;
        }
        let rows = if self.is_plain() {
            0
        } else {
            self.rows().len()
        };
        Some(rows)
    }

    /// Beside the terminal: the list over the diff, and the first file open without a click.
    pub fn set_stacked(&mut self, stacked: bool, cx: &mut Context<Self>) {
        if self.stacked == stacked {
            return;
        }
        self.stacked = stacked;
        self.shape_repo(cx);
        self.mode_again(cx);
        self.open_first(cx);
        cx.notify();
    }

    /// Opens the first changed file when the code is beside the terminal and none is open yet.
    pub(super) fn open_first(&mut self, cx: &mut Context<Self>) {
        if !self.stacked || self.open_path().is_some() || self.is_plain() {
            return;
        }
        if let Some(path) = self.top_file(cx) {
            self.open_file(path, cx);
        }
    }

    /// Whether anything changed here, shown or not.
    pub(super) fn has_files(&self) -> bool {
        self.rows().iter().any(|r| matches!(r, Row::File { .. }))
    }

    /// The file at the top of the list on screen, which is not the first the daemon names.
    pub(super) fn top_file(&self, cx: &App) -> Option<String> {
        let lines = lines(self.listed_rows(cx), &|_| true);
        lines.into_iter().find_map(|l| match l {
            Line::File { path, .. } => Some(path),
            Line::Dir { .. } | Line::Pending { .. } => None,
        })
    }

    /// The next look starts once the last answer is in: a slow repository is never asked twice.
    /// One more follows the end of the work, for what was written since the last look.
    pub(super) fn keep_current(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (mut last, mut held) = (false, 0);
            loop {
                cx.background_executor().timer(WORKING_RELOAD).await;
                let look = this.update(cx, |this, cx| {
                    let now = working(nav::store(cx).read(cx).data(), this.task());
                    if this.watch == Watch::Open && !this.asking() && (now || last) {
                        held = if this.has_selection(cx) && held < HELD {
                            held + 1
                        } else {
                            0
                        };
                        last = now || held > 0;
                        this.relist(held == 0, cx);
                    }
                });
                if look.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}
