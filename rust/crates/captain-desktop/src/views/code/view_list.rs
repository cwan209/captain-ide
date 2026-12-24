//! The code tab's list: the changed files under their folders, the subtasks not merged yet, and
//! the files whose comments outlived them. Part of [`super::CodeView`]; split off to keep `view.rs`
//! small.

use std::collections::HashMap;

use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, SharedString, Stateful, TestSupportExt as _, div, px, relative,
};

use super::super::changed::{Line, lines};
use super::super::model::Row;
use super::super::note::diff_note;
use super::super::review::{counts, gone};
use super::super::test_files::{HideTests, is_test};
use super::{CodeView, Shown};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

impl CodeView {
    /// Whether a file is left out of the list as a test. The open one never is: its diff would
    /// stand there without a row. Nor is one with comments, or an answer to one would go unseen.
    fn hides(&self, path: &str, commented: &HashMap<String, usize>) -> bool {
        is_test(path) && self.selected.as_deref() != Some(path) && !commented.contains_key(path)
    }

    /// The files with comments that are not done with, and how many each has.
    fn commented(&self, cx: &App) -> HashMap<String, usize> {
        let notes = self.notes.read(cx);
        counts(notes.threads(), notes.drafts(cx))
    }

    /// The rows the list shows. [`CodeView::rows`] has the hidden tests too.
    pub(in crate::views::code) fn listed_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = self.rows();
        if hiding(cx) && !self.is_plain() {
            let commented = self.commented(cx);
            rows.retain(|r| !matches!(r, Row::File { path, .. } if self.hides(path, &commented)));
        }
        rows
    }

    /// Nothing without a test among the changes. While they are hidden it says how many, so that
    /// nobody takes the change for smaller than it is.
    pub(super) fn tests_switch(&self, cx: &Context<Self>) -> Option<Button> {
        let rows = self.rows();
        let tests = rows.iter().filter_map(|r| match r {
            Row::File { path, .. } if is_test(path) => Some(path),
            _ => None,
        });
        let tests: Vec<&String> = tests.collect();
        if tests.is_empty() {
            return None;
        }
        let on = hiding(cx);
        let label = if on {
            let commented = self.commented(cx);
            let n = tests.iter().filter(|p| self.hides(p, &commented)).count();
            tf!("已隐藏测试文件：{n}", "Test files hidden: {n}")
        } else {
            t!("隐藏测试文件", "Hide test files").to_owned()
        };
        Some(
            parts::choice("code-hide-tests", label, on, cx)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| this.hide_tests(!on, cx))),
        )
    }

    fn hide_tests(&mut self, on: bool, cx: &mut Context<Self>) {
        cx.default_global::<HideTests>().set(on);
        let commented = self.commented(cx);
        let goes = |path: &str| is_test(path) && !commented.contains_key(path);
        // The open diff goes with its row, to the first file left.
        if on && self.selected.as_deref().is_some_and(goes) {
            self.selected = None;
            self.page = None;
            self.shown = Shown::Nothing;
            self.notes.update(cx, |n, cx| {
                n.put_away(cx);
            });
            if let Some(path) = self.top_file(cx) {
                self.open_file(path, cx);
            }
        }
        self.open_first(cx);
        cx.notify();
    }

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
        let notes = self.notes.read(cx);
        let (threads, drafts) = (notes.threads(), notes.drafts(cx));
        let counts = self.commented(cx);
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
        let (mut dirs, mut files) = (0, 0);
        let rows: Vec<AnyElement> = lines(self.listed_rows(cx), &|dir| !self.shut.contains(dir))
            .into_iter()
            .map(|line| {
                let n = if matches!(line, Line::Dir { .. }) {
                    &mut dirs
                } else {
                    &mut files
                };
                *n += 1;
                self.line(*n - 1, line, plain, &counts, cx)
            })
            .collect();
        let note = self.list_note(plain);
        v_flex()
            .id("code-files")
            // Fixed: as a flex child it shrank to fit whatever diff was open.
            .flex_none()
            .map(|d| {
                if self.stacked {
                    d.w_full().max_h(relative(0.4)).border_b_1()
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

    /// One line of the tree. `i` counts folders apart from the rest.
    fn line(
        &self,
        i: usize,
        line: Line,
        plain: bool,
        counts: &HashMap<String, usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let comments = |n: usize| tf!("{n} 条评论", "comments: {n}");
        match line {
            Line::Dir {
                depth,
                name,
                path,
                open,
                files,
            } => {
                // What a shut folder hides is still counted.
                let inside = format!("{path}/");
                let hidden = counts.iter().filter(|(p, _)| p.starts_with(&inside));
                let hidden: usize = hidden.map(|(_, n)| n).sum();
                let mut meta = Vec::new();
                if !open {
                    meta.push(crate::ui::language::files(files as u64));
                    meta.extend((hidden > 0).then(|| comments(hidden)));
                }
                let arrow = if open { "▾" } else { "▸" };
                Self::row(("code-dir", i), depth, arrow, &name, &meta.join(" · "), cx)
                    .test_support()
                    .aria_label(path.clone())
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.shut.remove(&path) {
                            this.shut.insert(path.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Line::File {
                depth,
                name,
                path,
                label,
                old,
                status,
                counts: changed,
                overlap,
            } => {
                let letter = status.letter().to_string();
                let mark = if plain { "" } else { letter.as_str() };
                let mut notes = Vec::new();
                notes.extend(old.map(|old| tf!("原来是 {old}", "was {old}")));
                notes.extend(
                    overlap.then(|| {
                        t!("不止一个子任务改了", "changed by several subtasks").to_owned()
                    }),
                );
                notes.extend(counts.get(&path).map(|n| comments(*n)));
                let selected = self.selected.as_ref() == Some(&path);
                Self::row(("code-row", i), depth, mark, &name, &changed, cx)
                    .test_support()
                    // The whole path: read out alone, a name does not say which file it is.
                    .aria_label(format!("{mark} {label}").trim_start().to_owned())
                    .aria_selected(selected)
                    .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
                    .when(!notes.is_empty(), |d| {
                        d.child(
                            div()
                                .pl(px(18.))
                                .text_xs()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(notes.join(" · ")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The daemon answers one connection in order: the file first, then the
                        // list asked again (#684), or the diff waits for a whole re-list.
                        this.open_file(path.clone(), cx);
                        this.relist(false, cx);
                    }))
                    .into_any_element()
            }
            Line::Pending {
                task_id,
                title,
                files,
            } => {
                let meta = tf!(
                    "还没合并 · {}",
                    "Not merged yet · {}",
                    crate::ui::language::files(files as u64)
                );
                Self::row(("code-row", i), 0, "⏳", &title, &meta, cx)
                    .test_support()
                    .aria_label(format!("⏳ {title}"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        nav::go(
                            Route::Task {
                                id: task_id.clone(),
                                tab: TaskTab::Code,
                            },
                            cx,
                        );
                    }))
                    .into_any_element()
            }
        }
    }

    /// The parts every line has: its mark or arrow, its name, and the grey words at the right.
    fn row(
        id: (&'static str, usize),
        depth: usize,
        mark: &str,
        name: &str,
        meta: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let depth = u8::try_from(depth).unwrap_or(u8::MAX);
        // A name may hold a line break, and a row is one line.
        let name = name.replace(char::is_control, " ");
        div()
            .id(id)
            .pl(px(12. + 12. * f32::from(depth)))
            .pr_3()
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                h_flex()
                    .gap_1()
                    .font_family(crate::ui::mono(cx))
                    .child(
                        div()
                            .min_w(px(14.))
                            .flex_none()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(mark.to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(Tone::Text.hsla(cx))
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(meta.to_owned()),
                    ),
            )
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

fn hiding(cx: &App) -> bool {
    cx.try_global::<HideTests>().is_some_and(HideTests::on)
}

fn no_repo_note() -> String {
    t!(
        "这个任务不用仓库，没有 diff：下面是它目录里的文件",
        "This task has no repo and no diff: below are the files in its folder"
    )
    .to_owned()
}
