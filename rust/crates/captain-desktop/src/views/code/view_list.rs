//! The code tab's list: the changed files, the subtasks not merged yet, and the files whose
//! comments outlived them. Part of [`super::CodeView`]; split off to keep `view.rs` small.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, SharedString, TestSupportExt as _, div, px, relative};

use super::super::model::Row;
use super::super::note::diff_note;
use super::super::review::{counts, gone};
use super::{CodeView, Shown};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::tone::Tone;
use crate::{t, tf};

impl CodeView {
    /// The line above the file list: the load error, the no-repo note, or the diff's own note.
    fn list_note(&self, plain: bool) -> Option<String> {
        match self.state.error(&self.task_id) {
            Some(e) => Some(e.to_owned()),
            None if plain => Some(no_repo_note()),
            None => self.state.diff(&self.task_id).and_then(diff_note),
        }
    }

    pub(super) fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let plain = self.state.is_plain(&self.task_id);
        let open = self.selected.clone();
        let notes = self.notes.read(cx);
        let (threads, drafts) = (notes.threads(), notes.drafts(cx));
        let counts = counts(threads, drafts);
        let all = self.rows();
        let listed: Vec<&str> = all
            .iter()
            .filter_map(|r| match r {
                Row::File { path, .. } => Some(path.as_str()),
                Row::Pending { .. } => None,
            })
            .collect();
        let lost = if plain || self.state.diff(&self.task_id).is_none() {
            Vec::new()
        } else {
            gone(threads, drafts, &listed)
        };
        let lost: Vec<AnyElement> = lost
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                let n = counts.get(&path).copied().unwrap_or(0);
                self.gone_row(i, path, n, cx).into_any_element()
            })
            .collect();
        let rows = all.into_iter().enumerate().map(|(i, row)| {
            let (label, mut meta, path, pending) = row_text(row, plain);
            if let Some(n) = path.as_ref().and_then(|p| counts.get(p)) {
                meta = tf!("{meta} · {n} 条评论", "{meta} · comments: {n}");
            }
            let selected = path.is_some() && path == open;
            let label: SharedString = label.into();
            div()
                .id(("code-row", i))
                .test_support()
                .aria_label(label.clone())
                .px_3()
                .py_1()
                // One line a file over the diff, two in the narrow column at the left.
                .when(self.stacked, |d| {
                    d.flex().items_center().justify_between().gap_2()
                })
                .cursor_pointer()
                .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
                .hover(|d| d.bg(Tone::Selected.hsla(cx)))
                .child(
                    div()
                        .min_w_0()
                        .font_family(crate::ui::mono(cx))
                        .text_color(Tone::Text.hsla(cx))
                        .child(label),
                )
                .when(!meta.is_empty(), |d| {
                    let meta = div().text_xs().text_color(Tone::Muted.hsla(cx)).child(meta);
                    d.child(meta.when(self.stacked, Styled::flex_none))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = path.clone() {
                        // The daemon answers one connection in order: the file first, then the
                        // list asked again (#684), or the diff waits for a whole re-list.
                        this.open_file(p, cx);
                        this.relist(false, cx);
                    } else if let Some(t) = pending.clone() {
                        nav::go(
                            Route::Task {
                                id: t,
                                tab: TaskTab::Code,
                            },
                            cx,
                        );
                    }
                }))
        });
        let note = self.list_note(plain);
        v_flex()
            .id("code-files")
            // Fixed: as a flex child it shrank to fit whatever diff was open.
            .flex_none()
            .map(|d| {
                if self.stacked {
                    d.w_full().max_h(relative(0.3)).border_b_1()
                } else {
                    // A share of a narrow window: 320 px left the diff a few letters a line there.
                    d.w(relative(0.36)).max_w(px(320.)).h_full().border_r_1()
                }
            })
            .overflow_y_scroll()
            .border_color(Tone::Border.hsla(cx))
            .children(note.map(|n| {
                div()
                    .p_2()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
            }))
            .children(rows)
            .children(lost)
    }

    /// A file whose comments outlived it in the diff.
    fn gone_row(
        &self,
        i: usize,
        path: String,
        n: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.selected.as_deref() == Some(path.as_str());
        let label: SharedString = path.clone().into();
        div()
            .id(("code-gone", i))
            .test_support()
            .aria_label(label.clone())
            .px_3()
            .py_1()
            .cursor_pointer()
            .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                div()
                    .font_family(crate::ui::mono(cx))
                    .text_color(Tone::Muted.hsla(cx))
                    .child(label),
            )
            .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(tf!(
                "已经不在 diff 里 · {n} 条评论",
                "No longer in the diff · comments: {n}"
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(&path, cx);
                this.shown = Shown::Gone(path.clone());
                cx.notify();
            }))
    }
}

fn no_repo_note() -> String {
    t!(
        "这个任务不用仓库，没有 diff：下面是它目录里的文件",
        "This task has no repo and no diff: below are the files in its folder"
    )
    .to_owned()
}

/// A file row's label and grey line, the file it opens, or the subtask it goes to.
fn row_text(row: Row, plain: bool) -> (String, String, Option<String>, Option<String>) {
    match row {
        Row::File {
            path,
            label,
            status,
            counts,
            overlap,
            ..
        } => {
            let mark = if plain {
                String::new()
            } else {
                format!("{} ", status.letter())
            };
            let meta = if overlap {
                tf!(
                    "{counts} · 不止一个子任务改了",
                    "{counts} · changed by several subtasks"
                )
            } else {
                counts
            };
            (format!("{mark}{label}"), meta, Some(path), None)
        }
        Row::Pending {
            task_id,
            title,
            files,
        } => (
            format!("⏳ {title}"),
            tf!(
                "还没合并 · {}",
                "Not merged yet · {}",
                crate::ui::language::files(files as u64)
            ),
            None,
            Some(task_id),
        ),
    }
}
