//! A patch file in the code tab: drawn as the diff it holds, its own text one click away. Part of
//! [`super::CodeView`].

use std::path::Path;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App};

use super::super::inner::{from_whole, is_patch, named};
use super::super::inner_draw::Inner;
use super::super::model::{Body, FileStatus, ReadResult, parse, read_call};
use super::super::repo::whole;
use super::super::review::Side;
use super::{BUILT_MAX, CodeView, Shown};
use crate::views::reader::file::is_markdown;

/// What is known of the open file as a patch.
#[derive(Default)]
pub(super) enum AsPatch {
    /// It is none, or it cannot be drawn.
    #[default]
    No,
    /// Its text is being read: the diff has only the lines around its changes.
    Reading,
    Yes(Inner),
}

impl CodeView {
    /// The open file as the diff it holds, when it is one and that is how it is to be shown.
    #[must_use]
    pub fn inner(&self) -> Option<&Inner> {
        self.held_diff().filter(|_| self.pages.patches)
    }

    /// The same, also while its text is shown.
    pub(super) const fn held_diff(&self) -> Option<&Inner> {
        match &self.shown {
            Shown::Patch {
                inner: AsPatch::Yes(inner),
                ..
            }
            | Shown::Text {
                inner: Some(inner), ..
            } => Some(inner),
            _ => None,
        }
    }

    /// The diff in a file of a task without a repository, which is compared to nothing.
    pub(super) fn held(&self, path: &str, body: &Body, cx: &mut App) -> Option<Inner> {
        let Body::Text(text) = body else {
            return None;
        };
        if is_markdown(Path::new(path)) || !is_patch(path, text) {
            return None;
        }
        let was = match &self.shown {
            Shown::Text { path: p, inner, .. } if p == path => inner.as_ref(),
            _ => None,
        };
        let place = (Arc::from(""), Side::New);
        Inner::read(text, place, (false, self.mode), was, cx)
    }

    pub(super) fn set_as_patch(&mut self, on: bool, cx: &mut Context<Self>) {
        self.pages.patches = on;
        cx.notify();
    }

    /// The text comments are placed in: the shown one is only part of a changed patch file.
    pub(super) fn text_for_notes(&self) -> Option<(&str, &Arc<str>)> {
        match (&self.shown, self.inner()) {
            (Shown::Patch { path, .. }, Some(inner)) => Some((path, &inner.full)),
            (Shown::Patch { path, text, .. }, None) => Some((path, text)),
            _ => None,
        }
    }

    /// Finds out whether the file whose diff is shown is a patch. `was`: what it was drawn as
    /// before it changed.
    pub(super) fn read_inner(&mut self, was: AsPatch, cx: &mut Context<Self>) {
        let Shown::Patch {
            path,
            text,
            cut,
            inner,
            ..
        } = &mut self.shown
        else {
            return;
        };
        let (path, outer, cut) = (path.clone(), text.clone(), *cut);
        let key = (self.task_id.clone(), path.clone());
        let old = match &was {
            AsPatch::Yes(old) => Some(old),
            _ => None,
        };
        let kept = self.inners.iter().find(|(k, _)| *k == key).map(|k| &k.1);
        if let Some(kept) = kept.filter(|k| old.is_none() && *k.full == *outer) {
            kept.set_mode(self.mode, cx);
            *inner = AsPatch::Yes(kept.clone());
            return;
        }
        let status = self.state.diff(&self.task_id).and_then(|d| {
            let mut files = d.files.iter();
            files.find(|f| f.path == path).map(|f| f.status)
        });
        if let Some((text, side)) = from_whole(&outer, status.unwrap_or_default()) {
            *inner = if is_patch(&path, &text) {
                Inner::read(&text, (outer, side), (cut, self.mode), old, cx)
                    .map_or(AsPatch::No, AsPatch::Yes)
            } else {
                AsPatch::No
            };
            self.keep_inner(key);
        } else if named(&path) && status != Some(FileStatus::Deleted) {
            // What is drawn now stays until the new text is here.
            *inner = if old.is_some() { was } else { AsPatch::Reading };
            self.read_whole(path, outer, cx);
        }
    }

    fn keep_inner(&mut self, key: (String, String)) {
        self.inners.retain(|(k, _)| *k != key);
        if let Shown::Patch {
            inner: AsPatch::Yes(inner),
            ..
        } = &self.shown
        {
            self.inners.push((key, inner.clone()));
            if self.inners.len() > BUILT_MAX {
                self.inners.remove(0);
            }
        }
    }

    /// A changed patch file: `outer` has only the lines around its changes.
    fn read_whole(&self, path: String, outer: Arc<str>, cx: &mut Context<Self>) {
        let task = self.task_id.clone();
        Self::send(&read_call(&task, &path), cx, move |this, reply, cx| {
            let mode = this.mode;
            let Shown::Patch {
                path: p,
                text,
                inner,
                ..
            } = &mut this.shown
            else {
                return;
            };
            if this.task_id != task || *p != path || !Arc::ptr_eq(text, &outer) {
                return;
            }
            let content = match reply
                .and_then(|v| parse::<ReadResult>("code.read", v))
                .map(|r| r.body())
            {
                Ok(Body::Text(content)) if is_patch(&path, &content) => content,
                _ => {
                    *inner = AsPatch::No;
                    return;
                }
            };
            let old = match &*inner {
                AsPatch::Yes(old) => Some(old.clone()),
                _ => None,
            };
            let full = whole(&content, &outer);
            *inner = full
                .and_then(|full| {
                    let full = (Arc::from(full), Side::New);
                    Inner::read(&content, full, (false, mode), old.as_ref(), cx)
                })
                .map_or(AsPatch::No, AsPatch::Yes);
        });
    }

    pub(super) fn inner_body(&self, inner: &Inner, cx: &App) -> AnyElement {
        if matches!(self.shown, Shown::Text { .. }) {
            return inner.draw(|d| d, cx); // nothing to comment on
        }
        let marks: Vec<_> = self.marks.2.iter().map(|m| inner.mark(m)).collect();
        let (cards, notes) = (self.notes.clone(), self.notes.clone());
        let (path, on) = (self.selected.clone().unwrap_or_default(), inner.clone());
        inner.draw(
            |diff| {
                diff.annotations(marks)
                    .render_annotation(move |a, _, cx| {
                        let (id, placed) = (a.id().to_string(), a.position().is_some());
                        cards.update(cx, |n, cx| n.card(&id, placed, cx))
                    })
                    .on_add_annotation(move |range, window, cx| {
                        if let Some(range) = on.outer(&path, range) {
                            notes.update(cx, |n, cx| n.comment_on(&range, &on.full, window, cx));
                        }
                    })
            },
            cx,
        )
    }
}
