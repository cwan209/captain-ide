//! Plan review: select rendered Markdown, comment, and the comment's source range is highlighted.
use std::ops::Range;

use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    base::text::TextView,
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        text::{RangeHighlight, TextViewState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};

use super::{comments::CommentBook, sample, tone};

#[derive(Debug)]
pub struct PlanPanel {
    text: Entity<TextViewState>,
    input: Entity<InputState>,
    book: CommentBook,
    /// The last non-empty selection, kept so clicking into the comment box does not lose it.
    pending: Option<Range<usize>>,
    status: SharedString,
}

impl PlanPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Hit-testable: tests and future click-to-comment map points to source offsets.
        let text = cx.new(|cx| TextViewState::markdown(sample::PLAN, cx).hit_testable(true));
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("写评论，回车或点按钮提交"));
        Self {
            text,
            input,
            book: CommentBook::new(sample::PLAN),
            pending: None,
            status: SharedString::default(),
        }
    }

    #[must_use]
    pub fn book(&self) -> &CommentBook {
        &self.book
    }

    #[must_use]
    pub fn text_state(&self) -> &Entity<TextViewState> {
        &self.text
    }

    fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.text.read(cx).selected_source_range();
        let Some(range) = live
            .filter(|r| !r.is_empty())
            .or_else(|| self.pending.clone())
        else {
            self.status = "先在左边选中计划里的文字".into();
            cx.notify();
            return;
        };
        let body = self.input.read(cx).value();
        match self.book.add(range, &body) {
            Ok(comment) => {
                self.status = format!("已评论 #{}", comment.id).into();
                self.pending = None;
                self.input.update(cx, |s, cx| s.set_value("", window, cx));
                gpui_kit::base::TextSelection::clear(window, cx);
                self.refresh_highlights(cx);
            }
            Err(e) => self.status = e.to_string().into(),
        }
        cx.notify();
    }

    fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        let ranges = self.book.anchored_ranges();
        let color = tone::comment_highlight(cx);
        let applied = self.text.update(cx, |state, cx| {
            let rendered = state.rendered_text();
            let highlights = ranges
                .into_iter()
                .filter_map(|r| rendered.range_for_source(r))
                .map(|r| RangeHighlight::new(r, color));
            state.set_range_highlights(highlights, cx)
        });
        if let Err(e) = applied {
            self.status = format!("高亮失败：{e:?}").into();
        }
    }

    fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }
}

impl Render for PlanPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let selected = self
            .pending
            .clone()
            .and_then(|r| self.book.source().get(r))
            .map(|q| format!("选中：{}", ellipsis(q, 40)));
        h_flex()
            .size_full()
            .items_start()
            .child(
                div()
                    .id("plan-text")
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .p_5()
                    .child(
                        TextView::new(&self.text)
                            .selectable(true)
                            .on_selection_change({
                                let this = this.clone();
                                move |selection, _, cx| {
                                    let range = selection
                                        .and_then(|s| s.source_range.clone())
                                        .filter(|r| !r.is_empty());
                                    let _ = this.update(cx, |p, cx| {
                                        if range.is_some() {
                                            p.pending = range;
                                            cx.notify();
                                        }
                                    });
                                }
                            }),
                    )
                    .context_menu(move |menu, _, _| {
                        let this = this.clone();
                        menu.item(PopupMenuItem::new("评论选中文字").on_click(
                            move |_, window, cx| {
                                let _ = this.update(cx, |p, cx| p.focus_input(window, cx));
                            },
                        ))
                    }),
            )
            .child(self.sidebar(selected, cx))
    }
}

impl PlanPanel {
    fn sidebar(&self, selected: Option<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id("comments")
            .w(px(300.))
            .h_full()
            .p_4()
            .gap_3()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.4))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(format!("评论（{}）", self.book.comments().len())),
            )
            .children(self.book.comments().iter().map(|c| {
                v_flex()
                    .id(("comment", c.id))
                    .test_support()
                    .aria_label(SharedString::from(format!("{}: {}", c.quote, c.body)))
                    .p_2()
                    .gap_1()
                    .rounded(theme.radius)
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("“{}”", ellipsis(&c.quote, 60))),
                    )
                    .child(div().text_sm().child(c.body.clone()))
            }))
            .child(div().flex_1())
            .children(selected.map(|s| {
                div()
                    .id("comment-selection")
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(s)
            }))
            .child(Input::new(&self.input).id("comment-input"))
            .child(
                Button::new("comment-add")
                    .primary()
                    .label("评论选中文字")
                    .on_click(cx.listener(|this, _, window, cx| this.add_comment(window, cx))),
            )
            .child(
                div()
                    .id("comment-status")
                    .test_support()
                    .aria_label(self.status.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.status.clone()),
            )
    }
}

fn ellipsis(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}…")
}
