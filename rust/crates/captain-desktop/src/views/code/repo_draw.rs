//! How [`super::RepoView`] looks: the tree or the found files, and the open file.

use std::ops::Range;

use gpui_kit::component::diff::{
    Diff, DiffDecoration, DiffHunkSeparator, DiffLineRange, DiffSide, DiffSpanHighlight, DiffState,
};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, CursorStyle, Entity, SharedString, TestSupportExt as _, div, px, relative,
    uniform_list,
};

use super::super::inner_draw::Inner;
use super::super::jump::Place;
use super::super::tree::TreeRow;
use super::jump::Places;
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
        // A name may hold a line break, and a row is one line.
        let name: SharedString = r.name.replace(char::is_control, " ").into();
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

    fn place(i: usize, p: &Place, cx: &mut Context<Self>) -> AnyElement {
        let at: SharedString = format!("{}:{}", p.path, p.line).into();
        let place = p.clone();
        v_flex()
            .id(("repo-place", i))
            .test_support()
            .aria_label(at.clone())
            .w_full()
            .h(px(44.))
            .justify_center()
            .px_3()
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                div()
                    .truncate()
                    // The file and the line are at its end.
                    .text_ellipsis_start()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(at),
            )
            .child(
                div()
                    .truncate()
                    .text_sm()
                    .font_family(crate::ui::mono(cx))
                    .child(p.text.trim().to_owned()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.go_to(&place, cx)))
            .into_any_element()
    }

    fn note(text: SharedString, cx: &Context<Self>) -> AnyElement {
        div()
            .id("repo-note")
            .test_support()
            .aria_label(text.clone())
            .px_3()
            .pb_1()
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(text)
            .into_any_element()
    }

    /// What a search found, in place of the tree.
    fn places(&self, p: &Places, cx: &Context<Self>) -> Vec<AnyElement> {
        let head = h_flex()
            .flex_none()
            .gap_2()
            .pl_3()
            .pr_2()
            .pb_1()
            .child(
                div()
                    .id("repo-places")
                    .test_support()
                    .aria_label(p.title.clone())
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(p.title.clone()),
            )
            .child(
                parts::secondary("repo-places-close", t!("回到文件", "Back to files"), cx)
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.close_places(cx))),
            );
        let (view, items) = (cx.entity(), p.items.clone());
        let list = uniform_list(
            "repo-lines",
            items.len(),
            move |range: Range<usize>, _, cx| {
                view.update(cx, |_, cx| {
                    let seen = items.get(range.clone()).unwrap_or_default();
                    let rows = range.zip(seen).map(|(i, p)| Self::place(i, p, cx));
                    rows.collect::<Vec<_>>()
                })
            },
        )
        .track_scroll(&self.places_scroll)
        .flex_1()
        .min_h_0();
        let mut out = vec![head.into_any_element()];
        out.extend(p.note.clone().map(|n| Self::note(n, cx)));
        out.push(list.into_any_element());
        out
    }

    /// The tree, or the files with the typed name.
    fn tree(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let (view, rows) = (cx.entity(), self.rows.clone());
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
        let typed = self.typed.trim();
        let search = (!typed.is_empty()).then(|| {
            let label = tf!(
                "在文件内容里搜“{typed}”",
                "Search the files' text for “{typed}”"
            );
            div().flex_none().px_2().pb_1().child(
                parts::secondary("repo-search-text", label, cx)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.search_text(cx))),
            )
        });
        let mut out = Vec::new();
        out.extend(search.map(IntoElement::into_any_element));
        out.extend(self.list_note().map(|n| Self::note(n, cx)));
        out.push(list.into_any_element());
        out
    }

    pub(super) fn files(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let body = match &self.places {
            Some(p) => self.places(p, cx),
            None => self.tree(cx),
        };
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
                    .flex_none()
                    .p_2()
                    .child(Input::new(input).id("repo-filter").small().cleanable(true))
            }))
            .children(body)
    }

    /// Over the open file: back and ahead, what could not be marked, and its changes one by one.
    fn header(&self, f: Option<&File>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let go = |id, label, tip: &'static str, back: bool, on: bool| {
            parts::secondary(id, label, cx)
                .small()
                .tooltip(tip)
                .disabled(!on)
                .on_click(cx.listener(move |this, _, _, cx| this.step(back, cx)))
        };
        let change = |state: &Entity<DiffState>, id, label, next: bool| {
            let state = state.clone();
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
        let note = f.map_or_else(SharedString::default, |f| self.note_over(f));
        let (back, ahead) = (!self.trail.back.is_empty(), !self.trail.ahead.is_empty());
        h_flex()
            .flex_none()
            .flex_wrap()
            .p_1()
            .gap_1()
            .child(go("repo-back", "←", t!("后退", "Back"), true, back))
            .child(go("repo-ahead", "→", t!("前进", "Forward"), false, ahead))
            .child(
                div()
                    .id("repo-file-note")
                    .test_support()
                    .aria_label(note.clone())
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(note),
            )
            .children(f.and_then(|f| self.raw_switch(f, cx)))
            .children(f.and_then(|f| {
                let inner = f.drawn(self.held).map(Inner::state);
                let state = inner.or_else(|| f.first_change.map(|_| &f.state))?;
                let (before, after) = (
                    t!("上一处改动", "Previous change"),
                    t!("下一处改动", "Next change"),
                );
                Some(
                    h_flex()
                        .gap_1()
                        .child(change(state, "repo-prev", before, false))
                        .child(change(state, "repo-next", after, true)),
                )
            }))
    }

    fn note_over(&self, f: &File) -> SharedString {
        if self.gone.as_ref() == Some(&f.path) {
            return t!(
                "这个文件已经不在了，下面是它之前的内容",
                "This file is gone: below is what it said before"
            )
            .into();
        }
        if f.drawn(self.held).is_some() {
            return t!(
                "这个文件是一个补丁，下面是它里面的改动",
                "This file is a patch: below are the changes in it"
            )
            .into();
        }
        let hint = t!(
            "按住 ⌘ 点一个名字，去它定义的地方",
            "⌘-click a name to go to its definition"
        );
        f.note.clone().unwrap_or_else(|| hint.into())
    }

    fn file(&self, f: &File, cx: &Context<Self>) -> AnyElement {
        let (clicked, hovered) = (cx.entity(), cx.entity());
        let went_to = f.went_to.map(|n| {
            let n = n as usize;
            let range = DiffLineRange::new(f.path.clone(), DiffSide::Modified, n, n);
            DiffDecoration::new(range)
        });
        let link = self.link.as_ref().map(|(at, span)| {
            DiffSpanHighlight::new(at.clone(), span.clone())
                .with_background(gpui_kit::transparent_black())
                .with_underline()
        });
        let diff = Diff::new(&f.state)
            .line_number(true)
            .sticky_header(true)
            .hunk_separator(DiffHunkSeparator::Simple)
            .soft_wrap(true)
            .decorations(went_to)
            .when(link.is_some(), |d| d.text_cursor(CursorStyle::PointingHand))
            .span_highlights(link)
            .on_text_hover(move |at, keys, _, cx| {
                hovered.update(cx, |this, cx| this.hover(at, keys, cx));
            })
            .on_text_click(move |at, ev, _, cx| {
                ev.modifiers().secondary(cx) && clicked.update(cx, |this, cx| this.jump(at, cx))
            });
        div()
            .id("repo-file")
            .test_support()
            .aria_label(f.path.clone())
            .flex_1()
            .min_h_0()
            .w_full()
            .child(diff)
            .into_any_element()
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
            Shown::File(f) => match f.drawn(self.held) {
                Some(inner) => {
                    let diff = div().flex_1().min_h_0().child(inner.draw(|d| d, cx));
                    diff.into_any_element()
                }
                None => self.file(f, cx),
            },
        };
        // Also over what cannot be shown, such as a picture: the way back is here.
        let header = match &self.shown {
            Shown::Nothing => None,
            Shown::File(f) => Some(self.header(Some(f), cx)),
            Shown::Loading | Shown::Note(_) => Some(self.header(None, cx)),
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
