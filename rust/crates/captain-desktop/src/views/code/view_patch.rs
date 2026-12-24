//! The code tab's patches: kept ones shown at once, fetched ahead one at a time, built diffs
//! reused when going back. Part of [`super::CodeView`]; split off to keep `view.rs` small.

use std::sync::Arc;

use gpui_kit::component::diff::{
    Diff, DiffFile, DiffLinePosition, DiffParseOptions, DiffSide, DiffState,
};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, TestSupportExt as _, div};

use super::super::editor_line::{first_line, same_place};
use super::super::flipped;
use super::super::grammars::with_languages;
use super::super::model::{Body, DiffResult, DiffView, diff_call, parse};
use super::super::patches::{Patch, Sig, has_lines, sig_in};
use super::inner::AsPatch;
use super::{BUILT_MAX, CodeView, STICKY_ROWS, Shown};
use crate::ui::tone::Tone;
use crate::views::task::editor::first_changed_line;
use crate::{t, tf};

impl CodeView {
    /// The file's line in the node's last list.
    pub(super) fn sig(&self, path: &str) -> Option<Sig> {
        self.state.diff(&self.task_id).and_then(|d| sig_in(d, path))
    }

    /// Show a patch, reusing the diff already built for the same text: no parse, and its
    /// colours (worked out in the background per diff) are kept.
    pub(super) fn show_patch(&mut self, path: &str, got: Patch, cx: &mut Context<Self>) {
        let Patch { text, cut } = got;
        let key = (self.task_id.clone(), path.to_owned());
        let mode = self.mode;
        // The same file with new content keeps its place: the person is reading it.
        let mut top = None;
        let mut on_screen = None;
        if let Shown::Patch {
            path: p,
            text: q,
            state,
            ..
        } = &self.shown
            && p == path
        {
            if **q == *text {
                return;
            }
            on_screen = Some(state.clone());
            // The first line is at the top too when the person went past the cards over it.
            let over = self.marks.2.iter().filter(|m| m.position().is_none());
            let past = over.count() > self.notes.read(cx).header_cards.borrow().len();
            top = state
                .read(cx)
                .top_visible_line(DiffSide::Modified)
                .filter(|l| past || u32::try_from(l.line()).is_ok_and(|n| n > first_line(q)))
                .and_then(|l| {
                    let at = u32::try_from(l.line()).ok()?;
                    let to = same_place(q, &text, at, STICKY_ROWS as usize)?;
                    Some(DiffLinePosition::new(
                        path.to_owned(),
                        l.side(),
                        to as usize,
                    ))
                });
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
            match DiffFile::parse_with(&text, DiffParseOptions::new().truncated_hunks(cut)) {
                Ok(files) => {
                    if top.is_none() {
                        // Starts at its top again: not without the comment being written.
                        self.notes.read(cx).reveal();
                    }
                    let files = with_languages(files);
                    // The diff on screen takes the new text itself: a new one knows its size only
                    // after its first draw, and was blank until the second.
                    let state = on_screen.unwrap_or_else(|| {
                        cx.new(|cx| DiffState::new(Vec::new(), cx).with_mode(mode))
                    });
                    state.update(cx, |s, cx| {
                        s.set_files(files, cx);
                        if let Some(top) = top {
                            s.scroll_to_line(top, cx);
                        }
                    });
                    state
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
        let was = match &mut self.shown {
            Shown::Patch { path: p, inner, .. } if p == path => std::mem::take(inner),
            _ => AsPatch::No,
        };
        self.shown = Shown::Patch {
            path: path.to_owned(),
            first: first_changed_line(&text),
            text,
            cut,
            state,
            inner: AsPatch::No,
        };
        self.read_inner(was, cx);
    }

    /// Lines or words of the open diff are selected: a new diff would drop them.
    pub(in crate::views::code) fn has_selection(&self, cx: &App) -> bool {
        if let Some(repo) = self.repo_on_screen() {
            return repo.read(cx).has_selection(cx);
        }
        if let Some(inner) = self.inner() {
            return inner.has_selection(cx);
        }
        matches!(&self.shown, Shown::Patch { state, .. } if {
            let s = state.read(cx);
            s.selected_lines().is_some() || !s.selected_text(cx).is_empty()
        })
    }

    /// A file that left the diff: its comments, the one being written too, are still there.
    pub(super) fn gone_page(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("code-gone-notes")
            .size_full()
            .p_3()
            .gap_3()
            .overflow_y_scroll()
            // By name: beside the terminal the list above shows only other files.
            .child(
                div()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!("{path} 现在没有改动", "{path} has no changes any more")),
            )
            .children(self.notes.update(cx, |n, cx| n.cards_of(path, cx)))
            .into_any_element()
    }

    /// Said over a patch whose end is missing.
    pub(super) fn cut_line(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let Shown::Patch {
            cut: true, text, ..
        } = &self.shown
        else {
            return None;
        };
        let text = if has_lines(text) {
            t!(
                "这个文件的改动太长，只显示前面一部分，后面的没有显示",
                "This file's changes are too long: only the first part is shown"
            )
        } else {
            t!(
                "这个文件有改动，但一行太长，这里显示不了，请在编辑器里看",
                "This file has changes, but its lines are too long to show here: see them in the editor"
            )
        };
        Some(
            div()
                .id("code-cut")
                .test_support()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(Tone::NeedsYou.hsla(cx))
                .child(text),
        )
    }

    /// Said over code that may read differently from what runs.
    pub(super) fn flipped_line(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let line = match &self.shown {
            Shown::Patch { text, .. } => flipped::in_patch(text),
            Shown::Text {
                body: Body::Text(text),
                ..
            } => flipped::in_text(text),
            _ => None,
        }?;
        Some(
            div()
                .id("code-flipped")
                .test_support()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(Tone::NeedsYou.hsla(cx))
                .child(tf!(
                    "第 {} 行有看不见的字符，会打乱显示的顺序：看到的可能和真正运行的不一样",
                    "Line {} has hidden characters that change the order text is shown in: what you see may not be what runs",
                    line
                )),
        )
    }

    /// The list is new: the open file may have changed with it.
    pub(super) fn follow(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.shown,
            Shown::Patch { .. } | Shown::Gone(_) | Shown::Error(_)
        ) {
            return;
        }
        let Some(path) = self.selected.clone() else {
            return;
        };
        let task = self.task_id.clone();
        let Some(d) = self.state.diff(&task) else {
            return;
        };
        let Some(sig) = sig_in(d, &path) else {
            // The person's comments on it, the one being written too, stay in sight.
            self.shown = Shown::Gone(path);
            return;
        };
        // Commits don't change; only a worktree's file can under the same line in the list.
        if d.view != DiffView::Worktree
            && let Some(p) = self.state.patches.fresh(&task, &path, Some(&sig))
        {
            self.show_patch(&path, p, cx);
            return;
        }
        self.fetch_patch(path, true, cx);
    }

    /// Ask for a file's patch and show it if that file is still the open one. `quiet`: nobody
    /// clicked, so a failure leaves what is shown.
    pub(super) fn fetch_patch(&mut self, path: String, quiet: bool, cx: &mut Context<Self>) {
        let task = self.task_id.clone();
        let sig = self.sig(&path);
        self.state.patches.unqueue(&task, &path);
        let call = diff_call(&task, Some(&path));
        Self::send(&call, cx, move |this, reply, cx| {
            let got = reply
                .and_then(|v| parse::<DiffResult>("code.diff", v))
                .map(Patch::of);
            if let Ok(Some(p)) = &got {
                this.state.patches.put(&task, &path, sig, p.clone());
            }
            if this.task_id != task || this.selected.as_deref() != Some(path.as_str()) {
                return;
            }
            match got {
                Ok(Some(p)) => this.show_patch(&path, p, cx),
                Ok(None) => {
                    let binary = t!("二进制文件，不显示内容", "Binary file, content not shown");
                    this.shown = Shown::Error(binary.into());
                }
                Err(e) if !quiet => {
                    this.shown = Shown::Error(crate::views::problem::reason(&e).into());
                }
                Err(_) => {}
            }
        });
    }

    /// The diff of the open file, with its comments.
    pub(super) fn patch_body(&self, state: &Entity<DiffState>, text: &Arc<str>) -> AnyElement {
        let (cards, notes, text) = (self.notes.clone(), self.notes.clone(), text.clone());
        // Wrapped, not clipped: split columns otherwise cut long lines at their edge
        // and only a shared sideways scroll shows the rest (desktop dogfood #604).
        let diff = Diff::new(state)
            .line_number(true)
            .sticky_header(true)
            .soft_wrap(true)
            .annotations(self.marks.2.iter().cloned())
            .render_annotation(move |a, _, cx| {
                let (id, placed) = (a.id().to_string(), a.position().is_some());
                cards.update(cx, |n, cx| n.card(&id, placed, cx))
            })
            .on_add_annotation(move |range, window, cx| {
                notes.update(cx, |n, cx| n.comment_on(range, &text, window, cx));
            });
        div()
            .id("code-diff")
            .test_support()
            .aria_label("diff")
            .size_full()
            .child(diff)
            .into_any_element()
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
                    .map(Patch::of)
                {
                    this.state.patches.put(&task, &path, sig, p);
                }
                this.prefetch(cx);
            },
        );
    }
}
