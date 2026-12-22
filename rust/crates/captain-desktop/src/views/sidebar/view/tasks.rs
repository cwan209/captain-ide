//! The sidebar's task rows.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, TestSupportExt as _, div, px, uniform_list};

use super::Sidebar;
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::model::{Data, Node};
use crate::t;
use crate::ui::menu::MenuExt as _;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu;
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;
use crate::views::task::menu::Item;
use crate::views::task::rows;

/// A row to draw, by id: the list asks for its rows after the store was read.
struct Shown {
    id: String,
    depth: usize,
    has_children: bool,
    open: bool,
}

impl Sidebar {
    /// What the task page's own tree list used to show after a title (Luke 12/21: one tree, here).
    fn meta(d: &Data, n: &Node, hovered: bool, cx: &App) -> Option<AnyElement> {
        let meta = rows::meta(d, n, hovered);
        (!meta.is_empty()).then(|| {
            let text = meta.join(" · ");
            div()
                .id(SharedString::from(format!("task-meta-{}", n.id)))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .flex_none()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element()
        })
    }

    /// The disclosure triangle: folds the task's tree without leaving the page.
    fn triangle(id: &str, open: bool, kids: bool, cx: &Context<Self>) -> impl IntoElement {
        let fold_id = id.to_owned();
        div()
            .id(SharedString::from(format!("fold-{id}")))
            .test_support()
            .aria_label(if open {
                t!("收起", "Collapse")
            } else {
                t!("展开", "Expand")
            })
            .w(px(12.))
            .text_color(Tone::Muted.hsla(cx))
            .when(kids, |t| {
                t.child(if open { "▾" } else { "▸" }).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        let store = this.store.read(cx);
                        this.rows.toggle(store.data(), &fold_id);
                        cx.notify();
                    },
                ))
            })
    }

    /// A right click hides the row's tooltip until the pointer comes back.
    fn hide_name<E: InteractiveElement>(line: E, id: &str, cx: &Context<Self>) -> E {
        let id = id.to_owned();
        line.on_mouse_down(
            gpui_kit::MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                this.pressed = Some(id.clone());
                cx.notify();
            }),
        )
    }

    /// The task list. Only the rows in view are made: with hundreds of tasks the others took most
    /// of every key press (12/22).
    pub(super) fn tasks(&self, current: Option<String>, cx: &Context<Self>) -> AnyElement {
        let shown: Vec<Shown> = (self.rows.rows(self.store.read(cx).data()).iter())
            .map(|r| Shown {
                id: r.node.id.clone(),
                depth: r.depth,
                has_children: r.has_children,
                open: r.open,
            })
            .collect();
        if shown.is_empty() {
            return div()
                .id("sidebar-tasks")
                .flex_1()
                .px_3()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("还没有任务", "No tasks yet"))
                .into_any_element();
        }
        uniform_list(
            "sidebar-tasks",
            shown.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                this.task_rows(&shown[range], current.as_deref(), cx)
            }),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn task_rows(
        &self,
        shown: &[Shown],
        current: Option<&str>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let d = store.data();
        let mut out = Vec::new();
        for row in shown {
            let Some(n) = d.node(&row.id) else { continue };
            let status = Status::of(d, n);
            let id = n.id.clone();
            let open_id = id.clone();
            let mut line = h_flex()
                .id(SharedString::from(format!("task-{id}")))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "{} · {}",
                    n.title,
                    status.label()
                )))
                .pl(px(12.
                    + 14.
                        * f32::from(
                            u16::try_from(row.depth).unwrap_or(u16::MAX),
                        )))
                .pr_2()
                .py_1()
                .gap_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(Tone::Selected.hsla(cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let to = Route::opening(this.store.read(cx).data(), &open_id);
                    nav::go(to, cx);
                }));
            if current == Some(id.as_str()) {
                line = line.bg(Tone::Selected.hsla(cx));
            }
            let triangle = Self::triangle(&id, row.open, row.has_children, cx);
            line = line
                .child(triangle)
                .child(div().w(px(14.)).child(StatusMark::new(
                    SharedString::from(format!("mark-{id}")),
                    status,
                )))
                .child(
                    div()
                        .id(SharedString::from(format!("title-{id}")))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(self.pressed.as_deref() != Some(id.as_str()), |d| {
                            d.tooltip(crate::ui::parts::whole(n.title.clone()))
                        })
                        .child(n.title.clone()),
                );
            let hovered = self.hovered.as_deref() == Some(id.as_str());
            let hover_id = id.clone();
            line = Self::hide_name(line, &id, cx)
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.pressed = None;
                        this.hovered = Some(hover_id.clone());
                    } else if this.hovered.as_deref() == Some(hover_id.as_str()) {
                        this.hovered = None;
                    }
                    cx.notify();
                }))
                .children(Self::meta(d, n, hovered, cx));
            if self.unseen.is_new(&id) {
                line = line.child(
                    div()
                        .text_xs()
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(Tone::Border.hsla(cx))
                        .text_color(Tone::Muted.hsla(cx))
                        .child(t!("刚完成", "Just done")),
                );
            }
            let menu = menu::of(&self.store, &id);
            let this = cx.entity().downgrade();
            let about = id.clone();
            let say: menu::Say = Rc::new(move |text, failed, cx| {
                let _ = this.update(cx, |s, cx| s.say(&about, text, failed, cx));
            });
            let (store, menu_id) = (self.store.clone(), id.clone());
            // The list lays a row out as wide as its text; held to the list, a long title gets its “…”.
            out.push(
                div()
                    .w_full()
                    .child(line.w_full().captain_menu_with(
                        menu,
                        Rc::new(move |picked, window, cx| {
                            if let Some(item) = Item::from_id(picked) {
                                menu::pick(&say, &store, &menu_id, item, window, cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out
    }
}
