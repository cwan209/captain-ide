//! The code tab's cache: each node's last diff, when it was asked for, and why it failed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use captain_protocol::CaptainError;
use serde_json::Value;

use crate::views::Call;

use super::model::{DiffResult, DiffView, Row, TreeResult, parse, rows, tree_call};
use super::patches::Patches;

/// A diff is a few git calls: while agents work, ask again at most this often.
pub const STALE: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct CodeState {
    diffs: HashMap<String, DiffResult>,
    asked: HashMap<String, Instant>,
    failed: HashMap<String, String>,
    /// A no-repo node's files (code.tree): it has no diff.
    plain: HashMap<String, TreeResult>,
    /// One-file patches already fetched, and those to fetch ahead.
    pub patches: Patches,
}

impl CodeState {
    /// Ask again when the node was never asked for or its diff is older than [`STALE`].
    #[must_use]
    pub fn wants_diff(&self, task_id: &str, now: Instant) -> bool {
        self.asked
            .get(task_id)
            .is_none_or(|t| now.saturating_duration_since(*t) >= STALE)
    }

    pub fn asked(&mut self, task_id: &str, now: Instant) {
        self.asked.insert(task_id.to_owned(), now);
    }

    /// Store a `code.diff` reply. A node without a repository then needs its file list.
    pub fn on_diff(&mut self, task_id: &str, reply: Result<Value, CaptainError>) -> Option<Call> {
        match reply.and_then(|v| parse::<DiffResult>("code.diff", v)) {
            Ok(d) => {
                self.failed.remove(task_id);
                let plain = d.view == DiffView::None;
                if !plain {
                    self.patches.plan(&d);
                }
                self.diffs.insert(task_id.to_owned(), d);
                plain.then(|| tree_call(task_id))
            }
            Err(e) => {
                self.failed
                    .insert(task_id.to_owned(), crate::views::problem::reason(&e));
                None
            }
        }
    }

    pub fn on_tree(&mut self, task_id: &str, reply: Result<Value, CaptainError>) {
        match reply.and_then(|v| parse::<TreeResult>("code.tree", v)) {
            Ok(t) => {
                self.plain.insert(task_id.to_owned(), t);
            }
            Err(e) => {
                self.failed
                    .insert(task_id.to_owned(), crate::views::problem::reason(&e));
            }
        }
    }

    #[must_use]
    pub fn diff(&self, task_id: &str) -> Option<&DiffResult> {
        self.diffs.get(task_id)
    }

    #[must_use]
    pub fn error(&self, task_id: &str) -> Option<&str> {
        self.failed.get(task_id).map(String::as_str)
    }

    /// The node works in a plain directory: show its files, not a diff.
    #[must_use]
    pub fn is_plain(&self, task_id: &str) -> bool {
        self.diffs
            .get(task_id)
            .is_some_and(|d| d.view == DiffView::None)
    }

    #[must_use]
    pub fn plain_files(&self, task_id: &str) -> Option<&TreeResult> {
        self.plain.get(task_id)
    }

    #[must_use]
    pub fn rows(&self, task_id: &str) -> Vec<Row> {
        self.diffs.get(task_id).map(rows).unwrap_or_default()
    }
}
