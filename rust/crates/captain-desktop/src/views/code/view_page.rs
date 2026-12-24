//! A Markdown file in the code tab as a document (`views::reader`): what a file of a task without
//! a repository opens as, and one click away from a diff. Part of [`super::CodeView`].

use std::path::{Path, PathBuf};

use gpui_kit::component::diff::DiffMode;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, Rems, SharedString, canvas, div, rems};
use serde_json::json;

use super::super::model::{Body, ReadResult, parse, read_call};
use super::{CodeView, Shown};
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{diff_mode, parts};
use crate::views::Call;
use crate::views::reader::doc::Doc;
use crate::views::reader::file::{MOST, is_markdown};
use crate::views::task::editor::Dir;

/// The narrowest place, in the text's own size, where a diff starts side by side.
const SPLIT_FROM: Rems = rems(34.);
/// Beside the terminal the code is read in passing: whole lines matter more there.
const SPLIT_STACKED_FROM: Rems = rems(56.);

/// The open file as a document.
pub(super) struct Page {
    path: String,
    source: String,
    /// Or why there is none.
    doc: Result<Entity<Doc>, SharedString>,
}

/// What the person chose last, kept from file to file.
#[derive(Debug, Clone, Copy)]
pub(super) struct AsPage {
    /// A diff is what a review reads.
    pub diffs: bool,
    /// A file with nothing to compare it to is there to be read.
    pub files: bool,
    /// A patch file as the diff it holds.
    pub patches: bool,
}

impl CodeView {
    /// Whether the open file is Markdown and to be shown as a document.
    pub(super) fn as_page(&self) -> bool {
        match &self.shown {
            Shown::Text {
                path,
                body: Body::Text(_),
                ..
            } => self.pages.files && is_markdown(Path::new(path)),
            Shown::Patch { path, .. } => self.pages.diffs && is_markdown(Path::new(path)),
            _ => false,
        }
    }

    fn set_as_page(&mut self, on: bool, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Text { .. }) {
            self.pages.files = on;
        } else {
            self.pages.diffs = on;
        }
        self.read_page(cx);
        cx.notify();
    }

    /// Reads the open file for its page, if it is shown as one.
    pub(super) fn read_page(&mut self, cx: &mut Context<Self>) {
        let path = match &self.shown {
            Shown::Text {
                path,
                body: Body::Text(text),
                ..
            } if self.as_page() => {
                let (path, text) = (path.clone(), text.clone());
                self.show_page(path, Body::Text(text), cx);
                return;
            }
            Shown::Patch { path, .. } if self.as_page() => path.clone(),
            _ => return,
        };
        let task = self.task_id.clone();
        Self::send(&read_call(&task, &path), cx, move |this, reply, cx| {
            if this.task_id != task || this.selected.as_deref() != Some(path.as_str()) {
                return;
            }
            match reply.and_then(|v| parse::<ReadResult>("code.read", v)) {
                Ok(r) => this.show_page(path, r.body(), cx),
                Err(e) => {
                    let why = crate::views::problem::reason(&e);
                    this.show_page(path, Body::Note(why), cx);
                }
            }
        });
    }

    fn show_page(&mut self, path: String, body: Body, cx: &mut Context<Self>) {
        let source = match body {
            Body::Text(text) if text.len() as u64 <= MOST => text,
            Body::Text(_) => {
                let doc = Err(t!(
                    "文件超过 256 KB，这里不排版。",
                    "The file is over 256 KB and is not rendered here."
                )
                .into());
                self.page = Some(Page {
                    path,
                    source: String::new(),
                    doc,
                });
                return;
            }
            Body::Note(why) => {
                self.page = Some(Page {
                    path,
                    source: String::new(),
                    doc: Err(why.into()),
                });
                return;
            }
        };
        // The same file again keeps its place: the person is reading it.
        if let Some(Page {
            path: p,
            source: s,
            doc: Ok(doc),
        }) = &mut self.page
            && *p == path
        {
            if *s != source {
                doc.update(cx, |d, cx| d.set(source.clone(), cx));
                *s = source;
            }
            return;
        }
        let doc = cx.new(|cx| Doc::new(source.clone(), None, cx));
        self.find_folder(&path, &doc, cx);
        self.page = Some(Page {
            path,
            source,
            doc: Ok(doc),
        });
    }

    /// The folder the file's links and pictures start in, which only the daemon knows.
    fn find_folder(&self, path: &str, doc: &Entity<Doc>, cx: &mut Context<Self>) {
        let call = Call::new("code.dir", json!({"taskId": self.task_id}));
        let (file, doc) = (PathBuf::from(path), doc.downgrade());
        Self::send(&call, cx, move |_, reply, cx| {
            let Ok(dir) = reply.and_then(|v| parse::<Dir>("code.dir", v)) else {
                return;
            };
            let folder = PathBuf::from(dir.path)
                .join(file)
                .parent()
                .map(Path::to_owned);
            let _ = doc.update(cx, |d, cx| d.set_base(folder, cx));
        });
    }

    pub(super) fn page_body(&self, cx: &Context<Self>) -> AnyElement {
        let note = |text: SharedString| {
            div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element()
        };
        match &self.page {
            Some(p) if self.selected.as_deref() == Some(p.path.as_str()) => match &p.doc {
                Ok(doc) => doc.clone().into_any_element(),
                Err(why) => note(why.clone()),
            },
            _ => note(t!("读取中…", "Loading…").into()),
        }
    }

    /// Notes how wide the diff may be each time it is laid out: side by side in a small window with
    /// large text was one letter a line (12/23).
    pub(super) fn room(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (this, before) = (cx.entity().downgrade(), self.mode);
        let picked = self
            .picked
            .is_some_and(|(stacked, _)| stacked == self.stacked);
        let from = if self.stacked {
            SPLIT_STACKED_FROM
        } else {
            SPLIT_FROM
        };
        canvas(
            move |bounds, window, cx| {
                let mode = if bounds.size.width < from.to_pixels(window.rem_size()) {
                    DiffMode::Unified
                } else {
                    DiffMode::Split
                };
                if !picked && mode != before {
                    // A redraw asked for while drawing is dropped.
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.set_mode(mode, cx));
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Side by side, unified, or for Markdown rendered; a file without a diff: rendered or source.
    pub(super) fn view_switch(&self, cx: &Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let page = self.as_page();
        let choice = |id: &'static str, label: &'static str, on: bool| {
            let view = view.clone();
            parts::choice(id, label, page == on, cx).on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_as_page(on, cx));
            })
        };
        let rendered = choice("code-page", t!("排版", "Rendered"), true);
        match &self.shown {
            Shown::Text { inner: None, .. } => h_flex()
                .gap_1()
                .child(rendered)
                .child(choice("code-source", t!("源码", "Source"), false))
                .into_any_element(),
            Shown::Patch { path, .. } | Shown::Text { path, .. } => {
                let drawn = self.held_diff().is_some();
                let raw = drawn && !self.pages.patches;
                let mode = (!page && !raw).then_some(self.mode);
                let own = view.clone();
                let own = parts::choice("code-raw", t!("原文", "As text"), raw, cx).on_click(
                    move |_, _, cx| {
                        let _ = own.update(cx, |this, cx| this.set_as_patch(false, cx));
                    },
                );
                let view = view.clone();
                diff_mode::switch(["code-split", "code-unified"], mode, cx, move |mode, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.pages.diffs = false;
                        this.pages.patches = true;
                        this.picked = Some((this.stacked, mode));
                        this.set_mode(mode, cx);
                    });
                })
                .when(is_markdown(Path::new(path)), |d| d.child(rendered))
                .when(drawn, |d| d.child(own))
                .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}
