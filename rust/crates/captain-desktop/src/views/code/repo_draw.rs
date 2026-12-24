//! How [`super::RepoView`] looks: the tree or the found files, and the open file.

use std::ops::Range;

use gpui_kit::component::diff::{Diff, DiffHunkSeparator};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, SharedString, TestSupportExt as _, div, px, relative, uniform_list};

use super::super::tree::TreeRow;
use super::{File, RepoView, Shown};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

impl RepoView {
    fn row(&self, i: usize, r: &TreeRow, cx: &mut Context<Self>) -> AnyElement {
        let status = self.changed.get(&r.path).copied();
        let holds = r.is_dir && self.changed_dirs.contains(&r.path);
        let selected = !r.is_dir && self.selected.as_ref() == Some(&r.path);
        let arrow = match (r.is_dir, r.open) {
            (true, true) => "▾",
            (true, false) => "▸",
            _ => "",
        };
        let (path, is_dir) = (r.path.clone(), r.is_dir);
        let name: SharedString = r.name.clone().into();
        let mark = match status {
            Some(s) => SharedString::from(s.letter().to_string()),
            None if holds => "•".into(),
            None => "".into(),
        };
        // A found file: its name first, since the folders alone can fill the row.
        let (name, dir) = match r.path.rsplit_once('/') {
            Some((dir, file)) if !is_dir && r.name == r.path => (
                file.to_owned().into(),
                Some(SharedString::from(dir.to_owned())),
            ),
            _ => (name, None),
        };
        let depth = u8::try_from(r.depth).unwrap_or(u8::MAX);
        h_flex()
            .id(("repo-row", i))
            .test_support()
            .aria_label(r.name.clone())
            .aria_selected(selected)
            .w_full()
            .h(px(24.))
            .pl(px(8. + 12. * f32::from(depth)))
            .pr_3()
            .gap_1()
            .cursor_pointer()
            .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(arrow),
            )
            .child(
                div()
                    .id(("repo-row-name", i))
                    .test_support()
                    .aria_label(name.clone())
                    .min_w_0()
                    .truncate()
                    .when(dir.is_none(), Styled::flex_1)
                    .when(is_dir, Styled::text_ellipsis_start)
                    .font_family(crate::ui::mono(cx))
                    .text_color(Tone::Text.hsla(cx))
                    .when(status.is_some() || holds, |d| {
                        d.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    })
                    .child(name),
            )
            .children(dir.map(|dir| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_start()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(dir)
            }))
            .child(
                div()
                    .flex_none()
                    .font_family(crate::ui::mono(cx))
                    .text_color(Tone::Caution.hsla(cx))
                    .child(mark),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.click(path.clone(), is_dir, cx)))
            .into_any_element()
    }

    fn list_note(&self) -> Option<SharedString> {
        if let Some(e) = &self.error {
            return Some(e.clone());
        }
        if !self.listed {
            return Some(t!("正在读取文件…", "Loading the files…").into());
        }
        if self.rows.is_empty() && self.cut {
            // It may be among the rest.
            return Some(
                tf!(
                    "前 {} 个文件里没有这个名字；文件太多，后面的没有列出",
                    "Not among the first {} files; there are too many to list the rest",
                    self.files.len()
                )
                .into(),
            );
        }
        if self.rows.is_empty() {
            return Some(t!("没有这个名字的文件", "No file with this name").into());
        }
        self.cut.then(|| {
            tf!(
                "文件太多，只列出前 {} 个",
                "Too many files: only the first {} are listed",
                self.files.len()
            )
            .into()
        })
    }

    pub(super) fn files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let rows = self.rows.clone();
        let list = uniform_list(
            "repo-files",
            rows.len(),
            move |range: Range<usize>, _, cx| {
                view.update(cx, |this, cx| {
                    let seen = rows.get(range.clone()).unwrap_or_default();
                    let rows = range.zip(seen).map(|(i, r)| this.row(i, r, cx));
                    rows.collect::<Vec<_>>()
                })
            },
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        v_flex()
            .flex_none()
            .border_color(Tone::Border.hsla(cx))
            .map(|d| {
                if self.stacked {
                    d.w_full().h(relative(0.35)).border_b_1()
                } else {
                    d.w(relative(0.36)).max_w(px(320.)).h_full().border_r_1()
                }
            })
            .children(self.filter.as_ref().map(|(input, _)| {
                div()
                    .p_2()
                    .child(Input::new(input).id("repo-filter").small().cleanable(true))
            }))
            .children(self.list_note().map(|n| {
                div()
                    .id("repo-note")
                    .test_support()
                    .aria_label(n.clone())
                    .px_3()
                    .pb_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
            }))
            .child(list)
    }

    /// Over a file with changes: to the next one and back, and what could not be marked.
    fn header(&self, f: &File, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let step = |id, label, next: bool| {
            let state = f.state.clone();
            parts::secondary(id, label, cx)
                .small()
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| {
                        if next {
                            s.next_change(cx);
                        } else {
                            s.previous_change(cx);
                        }
                    });
                })
        };
        let gone = (self.gone.as_ref() == Some(&f.path)).then(|| {
            SharedString::from(t!(
                "这个文件已经不在了，下面是它之前的内容",
                "This file is gone: below is what it said before"
            ))
        });
        let note = gone.or_else(|| f.note.clone());
        (f.first_change.is_some() || note.is_some()).then(|| {
            let note = note.unwrap_or_else(|| {
                let colours = t!(
                    "绿色和红色是这个任务改的行",
                    "Green and red are this task's changes"
                );
                colours.into()
            });
            h_flex()
                .flex_none()
                .p_1()
                .pl_3()
                .gap_2()
                .child(
                    div()
                        .id("repo-file-note")
                        .test_support()
                        .aria_label(note.clone())
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(note),
                )
                .when(f.first_change.is_some(), |d| {
                    d.child(step(
                        "repo-prev",
                        t!("上一处改动", "Previous change"),
                        false,
                    ))
                    .child(step(
                        "repo-next",
                        t!("下一处改动", "Next change"),
                        true,
                    ))
                })
        })
    }

    pub(super) fn detail(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let say = |text: SharedString| {
            div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element()
        };
        let body = match &self.shown {
            Shown::Nothing => say(t!("选一个文件来看", "Pick a file to read").into()),
            Shown::Loading => say(t!("读取中…", "Loading…").into()),
            Shown::Note(n) => say(n.clone()),
            Shown::File(f) => div()
                .id("repo-file")
                .test_support()
                .aria_label(f.path.clone())
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    Diff::new(&f.state)
                        .line_number(true)
                        .sticky_header(true)
                        .hunk_separator(DiffHunkSeparator::Simple)
                        .soft_wrap(true),
                )
                .into_any_element(),
        };
        let header = match &self.shown {
            Shown::File(f) => self.header(f, cx),
            _ => None,
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!self.stacked, Styled::h_full)
            .children(header)
            .child(body)
    }
}
