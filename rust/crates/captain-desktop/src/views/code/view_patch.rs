//! The code tab's patches: kept ones shown at once, fetched ahead one at a time, built diffs
//! reused when going back. Part of [`super::CodeView`]; split off to keep `view.rs` small.

use std::sync::Arc;

use gpui_kit::component::diff::{DiffFile, DiffState};
use gpui_kit::prelude::*;

use super::super::grammars::with_languages;
use super::super::model::{DiffResult, diff_call, parse};
use super::super::patches::{Sig, sig_in};
use super::{BUILT_MAX, CodeView, Shown};
use crate::tf;
use crate::views::task::editor::first_changed_line;

impl CodeView {
    /// The file's line in the node's last list.
    pub(super) fn sig(&self, path: &str) -> Option<Sig> {
        self.state.diff(&self.task_id).and_then(|d| sig_in(d, path))
    }

    /// Show a patch, reusing the diff already built for the same text: no parse, and its
    /// colours (worked out in the background per diff) are kept.
    pub(super) fn show_patch(&mut self, path: &str, text: Arc<str>, cx: &mut Context<Self>) {
        let key = (self.task_id.clone(), path.to_owned());
        let mode = self.mode;
        if let Shown::Patch {
            path: p, text: q, ..
        } = &self.shown
            && p == path
            && **q == *text
        {
            return;
        }
        let kept = self
            .built
            .iter()
            .position(|(k, q, _)| *k == key && **q == *text);
        let state = if let Some(i) = kept {
            let entry = self.built.remove(i);
            entry.2.update(cx, |s, cx| s.set_mode(mode, cx));
            entry.2
        } else {
            match DiffFile::parse(&text) {
                Ok(files) => {
                    let files = with_languages(files);
                    cx.new(|cx| DiffState::new(files, cx).with_mode(mode))
                }
                Err(e) => {
                    self.shown = Shown::Error(
                        tf!(
                            "diff 读不懂：第 {} 行 {}",
                            "Could not read the diff: line {} {}",
                            e.line(),
                            e.message()
                        )
                        .into(),
                    );
                    return;
                }
            }
        };
        self.built.retain(|(k, _, _)| *k != key);
        self.built.push((key, text.clone(), state.clone()));
        if self.built.len() > BUILT_MAX {
            self.built.remove(0);
        }
        self.shown = Shown::Patch {
            path: path.to_owned(),
            first: first_changed_line(&text),
            text,
            state,
        };
    }

    /// Fetch the next queued patch ahead, one at a time so the daemon stays free for clicks.
    pub(super) fn prefetch(&mut self, cx: &mut Context<Self>) {
        if self.prefetching {
            return;
        }
        let Some((task, path)) = self.state.patches.take_next() else {
            return;
        };
        let sig = self.state.diff(&task).and_then(|d| sig_in(d, &path));
        self.prefetching = true;
        Self::send(
            &diff_call(&task, Some(&path)),
            cx,
            move |this, reply, cx| {
                this.prefetching = false;
                if let Ok(Some(p)) = reply
                    .and_then(|v| parse::<DiffResult>("code.diff", v))
                    .map(|d| d.patch)
                {
                    this.state.patches.put(&task, &path, sig, p.into());
                }
                this.prefetch(cx);
            },
        );
    }
}
