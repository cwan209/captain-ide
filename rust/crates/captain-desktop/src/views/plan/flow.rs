//! The page's text and task table as one scrolling list (`document.rs`): what its rows are, how
//! each is drawn, and which words are marked.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Hsla, MouseButton, SharedString, TestSupportExt as _, Window, div,
    list, px,
};

use super::anchor::highlights;
use super::document::Row;
use super::page::PlanPage;
use super::popover::Pop;
use super::sections::{Section, of_task};
use crate::t;
use crate::ui::diagram::with_diagrams;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::tone::Tone;
use crate::ui::{parts, scroll};
use crate::views::captain::links;

impl PlanPage {
    /// Puts what was read into the list. The page stays where it was scrolled to.
    pub(super) fn lay_out(&mut self, cx: &mut Context<Self>) {
        let md = self.data.doc.as_ref().map_or("", |d| d.markdown.as_str());
        let folded = (!self.unfolded)
            .then(|| super::fold::region(&self.data))
            .flatten();
        // A draft that is started turns into one without the text changing.
        let bare = super::model::no_plan(&self.data).is_some()
            && self
                .data
                .doc
                .as_ref()
                .is_some_and(|d| d.prose().trim().is_empty());
        let mut changed = Vec::new();
        if md != self.shown || folded != self.folded || bare != self.bare {
            self.bare = bare;
            self.folded = folded;
            let before = std::mem::replace(&mut self.shown, md.to_owned());
            let was = self.doc.texts();
            self.doc.set(&self.data, self.folded.as_ref(), bare, cx);
            let now = self.doc.texts();
            changed = (0..now.len())
                .filter(|i| was.get(*i) != now.get(*i))
                .collect();
            self.pending = None;
            // The words a new comment is about may have moved; a thread finds its words again.
            self.follow_words(&before, cx);
        }
        let section = self.section();
        self.table.update(cx, |t, cx| t.show_only(section, cx));
        self.doc.set_rows(self.rows(), &changed);
    }

    /// Scrolls the box that adds a task back into the window.
    pub(super) fn reveal_add(&self, cx: &mut Context<Self>) {
        let list = &self.doc.list;
        let hidden = self.table.read(cx).add_ends() - list.viewport_bounds().bottom();
        if hidden > px(0.) {
            list.scroll_by(hidden + px(8.));
            cx.notify();
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = match self.parts().filter(|_| !self.source) {
            Some(parts) => self.part_rows(parts),
            None => self.text_rows(),
        };
        let first = self.section().is_none_or(|s| s == Section::Overview);
        if first && self.comments_inline() && self.talk.iter().any(|c| c.loose) {
            rows.push(Row::Talk);
        }
        rows
    }

    /// Whether comments sit under their words instead of in a column beside the text.
    pub(super) fn comments_inline(&self) -> bool {
        self.narrow || self.parts().is_some()
    }

    fn text_rows(&self) -> Vec<Row> {
        let no_plan = super::model::no_plan(&self.data).is_some();
        let mut rows = Vec::new();
        if no_plan {
            rows.push(Row::NoPlan);
        }
        if self.source {
            rows.push(Row::Source);
        } else {
            // Folded, there is something to open; opened, something to close.
            if self.folded.is_some() || self.unfolded {
                rows.push(Row::Brief);
            }
            rows.extend((0..self.doc.count()).map(Row::Piece));
        }
        // Adding a row there would not plan a task that already ran.
        if !no_plan {
            rows.extend([Row::TasksHead, Row::Tasks]);
        }
        rows
    }

    /// Marks wait for the Markdown to finish parsing; render calls this until they land.
    pub(super) fn paint_highlights(&mut self, cx: &mut Context<Self>) {
        if !self.highlights_stale {
            return;
        }
        let tint = Tone::Caution.hsla(cx);
        let open = match &self.pop {
            Some(Pop::Thread(id)) => Some(id.as_str()),
            _ => None,
        };
        let marks: Vec<(Range<usize>, Hsla)> = self
            .data
            .doc
            .as_ref()
            .map(|doc| highlights(&self.data, doc))
            .unwrap_or_default()
            .into_iter()
            // The words of the open thread stand out from the other marked ones.
            .map(|(id, r)| {
                let strong = open == Some(id.as_str());
                (r, tint.opacity(if strong { 0.5 } else { 0.25 }))
            })
            .collect();
        self.highlights_stale = !self.doc.highlight(&marks, cx);
    }

    fn row(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.doc.rows.get(at) else {
            return div().into_any_element();
        };
        let body = match row {
            Row::NoPlan => div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .children(super::model::no_plan(&self.data))
                .into_any_element(),
            Row::Brief => self.fold_button(cx),
            Row::Piece(i) => self.piece(*i, cx),
            Row::Goal => self.goal(cx),
            Row::Opening => self.opening(cx),
            Row::Decisions => self.decisions(cx),
            Row::Decision(i) => self.decision(*i, cx),
            Row::Risks => super::parts_view::heading(t!("风险", "Risks")),
            Row::Risk(i) => self.risk(*i, cx),
            Row::Notes => super::parts_view::heading(t!("备注", "Notes")),
            Row::Source => div()
                .font_family(crate::ui::mono(cx))
                .text_sm()
                .child(SharedString::from(self.shown.clone()))
                .into_any_element(),
            Row::Talk => super::parts_view::heading(t!("其他评论", "Other comments")),
            Row::TasksHead => self.tasks_head(window, cx),
            Row::Tasks => div()
                .track_focus(&self.doc.in_table)
                .child(self.table.clone())
                .into_any_element(),
        };
        div()
            .w_full()
            .px_5()
            .when(at == 0, Styled::pt_5)
            // The heading belongs to the table under it.
            .pb(px(if *row == Row::TasksHead { 4. } else { 16. }))
            .when(at + 1 == self.doc.rows.len(), Styled::pb_5)
            .child(body)
            .children(self.comments_under(at, row, cx))
            .into_any_element()
    }

    /// Scrolls to a task's row; `false` when the table was not drawn yet and only its top is known:
    /// then it is there to ask again on the next frame.
    pub(super) fn go_to_task(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.choose(of_task(&self.data, id), cx);
        let down = self.table.update(cx, |t, cx| t.point_at(id, cx));
        self.doc.go_to_task(down.unwrap_or_default());
        cx.notify();
        down.is_some()
    }

    fn tasks_head(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let go = Rc::new(move |id: &str, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |p, cx| {
                p.go_to_task_soon(id, window, cx);
            });
        });
        let table = self.table.clone();
        let head = table.update(cx, |t, cx| t.head(go, window, cx));
        div().pt_2().child(head).into_any_element()
    }

    /// The open comments on what a row shows, in the same place as the words.
    fn comments_under(&self, at: usize, row: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.comments_inline() {
            return None;
        }
        self.under(
            |c| match (&c.range, row) {
                _ if c.loose => *row == Row::Talk,
                (Some(r), _) => self.doc.row_at(r.start) == Some(at),
                (None, _) => {
                    *row == Row::Tasks
                        && self.section().is_none_or(|s| self.section_of(c) == Some(s))
                }
            },
            cx,
        )
    }

    /// Opens and closes the task's own brief.
    fn fold_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = super::fold::label(&self.data, self.brief_open());
        // Its own width, or the label stands in the middle of the page.
        h_flex()
            .child(
                parts::quiet("plan-brief-toggle", label).on_click(cx.listener(|p, _, _, cx| {
                    p.unfolded = !p.brief_open();
                    p.shut = !p.unfolded;
                    p.landed(cx);
                })),
            )
            .into_any_element()
    }

    pub(super) fn follow_link(&self, url: &str, cx: &mut Context<Self>) {
        let opened = links::open_in_task(url, &self.data.root_id, cx);
        cx.spawn(async move |this, cx| {
            if let Some((text, tone)) = opened.await {
                let _ = this.update(cx, |p, cx| p.say((text, tone == Tone::NeedsYou), cx));
            }
        })
        .detach();
    }

    /// One piece of the text as Markdown shows it.
    fn piece(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        self.piece_with(i, |v| v, cx)
    }

    /// One piece of the text: selecting words in it opens the comment box, a click on marked ones
    /// their thread. The table has its own clicks.
    pub(super) fn piece_with(
        &self,
        i: usize,
        look: impl FnOnce(TextView) -> TextView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (this, linked) = (cx.entity().downgrade(), cx.entity().downgrade());
        let view = self.doc.view(i).map(look).map(|v| {
            // Task text is plain words, not HTML: `<name>` must show as written.
            v.markdown_extensions(with_diagrams(MarkdownExtensions::default().raw_html(false)))
                .selectable(true)
                // An agent wrote the plan: without this a link could start anything on this Mac.
                .on_link_click(move |url, ev, _, cx| {
                    if !ev.is_right_click() {
                        let _ = linked.update(cx, |p, cx| p.follow_link(url, cx));
                    }
                })
                .link_tooltip(|url, window, cx| parts::whole(url.clone())(window, cx))
                .on_selection_change(move |sel, window, cx| {
                    let Some(sel) = sel.filter(|s| s.source_range.is_some()) else {
                        return;
                    };
                    let at = sel.position;
                    let _ = this.update(cx, |p, cx| {
                        if let Some(r) = p.doc.selected(cx) {
                            p.open_new(r, at, window, cx);
                        }
                    });
                })
        });
        div()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, ev: &gpui_kit::MouseDownEvent, _, _| {
                    p.down_at = Some(ev.position);
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::doc_up))
            .children(view)
            .into_any_element()
    }

    pub(super) fn document(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let menu = Menu::new()
            .item(
                "comment",
                t!("评论选中文字", "Comment on selection"),
                Some('c'),
            )
            .item(
                "source",
                if self.source {
                    t!("看渲染", "Rendered")
                } else {
                    t!("看源码", "Source")
                },
                Some('s'),
            );
        v_flex()
            .id("plan-doc")
            .test_support()
            .aria_label(t!("计划正文", "Plan text"))
            .flex_1()
            // Long lines wrap inside the document instead of pushing the column off the window.
            .min_w_0()
            .h_full()
            .child(scroll::with_bar(
                list(
                    self.doc.list.clone(),
                    cx.processor(|p, at, window, cx| p.row(at, window, cx)),
                )
                .size_full(),
                &self.doc.list,
            ))
            .captain_menu(
                Rc::new(menu),
                Rc::new(move |id, window, cx| {
                    let _ = this.update(cx, |p, cx| {
                        if id == "comment" {
                            p.comment_selection(window, cx);
                        } else {
                            p.source = !p.source;
                            p.highlights_stale = true;
                            p.lay_out(cx);
                            cx.notify();
                        }
                    });
                }),
            )
    }
}
