//! The sidebar's GPUI view: Home, Needs you with its red count, the main tasks (the current one
//! unfolded, #418), t!("+ 新任务", "+ New task"), and 资料 / 连接器 / 归档 at the bottom. A click on a task opens its
//! page; the triangle folds its tree. The selection follows the page shown, so going to a task
//! from anywhere unfolds its tree here. It is the only task tree beside a task's terminal (Luke
//! 12/21), so its rows carry the waits, progress and cost the page's own list had.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, SharedString, Subscription, TestSupportExt as _, Window, div, px,
    uniform_list,
};
use std::ops::Range;
use std::rc::Rc;

use super::rows::Rows;
use super::unseen::Unseen;
use crate::app::nav::{self, Nav};
use crate::app::routes::Route;
use crate::store::Store;
use crate::store::model::{Data, Node};
use crate::t;
use crate::ui::menu::MenuExt as _;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::library::{self, Shelf};
use crate::views::problem::was_offline;
use crate::views::settings::browser;
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;
use crate::views::task::menu::Item;
use crate::views::task::rows;

/// How long a menu pick's outcome stays under the tasks.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);

/// A row to draw, by id: the list asks for its rows after the store was read.
struct Shown {
    id: String,
    depth: usize,
    has_children: bool,
    open: bool,
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Sidebar {
    store: Entity<Store>,
    nav: Entity<Nav>,
    rows: Rows,
    unseen: Unseen,
    /// How the last menu pick went: the text, and whether it failed.
    notice: Option<(String, bool)>,
    /// The task a failure is about: once it is archived or deleted, the failure is over.
    notice_about: Option<String>,
    /// The task row under the pointer: only it shows its cost.
    hovered: Option<String>,
    /// The row right-clicked last: its name would cover the menu's first entries.
    pressed: Option<String>,
    _subs: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (store, nav) = (nav::store(cx), nav::navigator(cx));
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                let data = store.read(cx).data();
                this.unseen.update(data);
                if (this.notice_about.as_ref()).is_some_and(|id| data.node(id).is_none()) {
                    this.notice_about = None;
                    this.notice = None;
                }
                if data.connected {
                    this.notice.take_if(|(text, _)| was_offline(text));
                }
                cx.notify();
            }),
            cx.observe(&nav, |this, nav, cx| {
                if let Route::Task { id, .. } = nav.read(cx).current().clone() {
                    this.follow(&id, cx);
                }
                cx.notify();
            }),
        ];
        let mut unseen = Unseen::default();
        unseen.update(store.read(cx).data());
        Self {
            store,
            nav,
            rows: Rows::default(),
            unseen,
            notice: None,
            notice_about: None,
            hovered: None,
            pressed: None,
            _subs: subs,
        }
    }

    fn notice(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        self.notice.clone().map(|(text, err)| {
            parts::closable(
                "sidebar-notice",
                div()
                    .id("sidebar-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .px_3()
                    .text_xs()
                    .text_color(if err { Tone::Caution } else { Tone::Muted }.hsla(cx))
                    .child(text),
                err,
                cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }),
                cx,
            )
        })
    }

    /// Shows how a menu pick went. It goes after a while (#604: it read as the task's state long
    /// after the fact); a failure stays until it is closed, the next pick, or its task is gone.
    pub fn say(&mut self, task: &str, text: String, failed: bool, cx: &mut Context<Self>) {
        self.notice_about = failed.then(|| task.to_owned());
        self.notice = Some((text.clone(), failed));
        cx.notify();
        if failed || browser::is_pending(&text) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(t, _)| *t == text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The page moved to task `id`: select it, unfold its main task, and it is no longer news.
    fn follow(&mut self, id: &str, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let d = store.data();
        if d.node(id).is_some() {
            self.rows.select(d, id);
            let root = d.root_of(id).to_owned();
            self.unseen.seen(&root);
        }
    }

    /// A row that goes to `to`; `count` is the red number of things waiting.
    fn entry(
        id: &'static str,
        label: &'static str,
        selected: bool,
        to: Route,
        count: usize,
        cx: &App,
    ) -> AnyElement {
        let aria = if count > 0 {
            format!("{label} {count}")
        } else {
            label.to_owned()
        };
        h_flex()
            .id(id)
            .test_support()
            .aria_label(SharedString::from(aria))
            .px_3()
            .py_1()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .when(selected, |r| r.bg(Tone::Selected.hsla(cx)))
            .on_click(move |_, _, cx| nav::go(to.clone(), cx))
            .child(div().flex_1().child(label))
            .when(count > 0, |r| {
                // The one red thing here: it waits on the person.
                r.child(
                    div()
                        .text_color(Tone::NeedsYou.hsla(cx))
                        .child(count.to_string()),
                )
            })
            .into_any_element()
    }

    /// The fixed pages under the task list.
    fn pages(route: &Route, cx: &App) -> impl IntoElement {
        v_flex()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .pt_1()
            .child(Self::entry(
                "sidebar-library",
                library::name(),
                Shelf::of(route).is_some(),
                Shelf::Knowledge.route(),
                0,
                cx,
            ))
            .child(Self::entry(
                "sidebar-connectors",
                t!("连接器", "Connectors"),
                *route == Route::Connectors,
                Route::Connectors,
                0,
                cx,
            ))
            .child(Self::entry(
                "sidebar-archive",
                t!("归档", "Archive"),
                *route == Route::Archive,
                Route::Archive,
                0,
                cx,
            ))
            .child(Self::entry(
                "sidebar-settings",
                t!("设置", "Settings"),
                *route == Route::Settings,
                Route::Settings,
                0,
                cx,
            ))
    }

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
    fn tasks(&self, current: Option<String>, cx: &Context<Self>) -> AnyElement {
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
            let menu = super::menu::of(&self.store, &id);
            let this = cx.entity().downgrade();
            let about = id.clone();
            let say: super::menu::Say = Rc::new(move |text, failed, cx| {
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
                                super::menu::pick(&say, &store, &menu_id, item, window, cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            );
        }
        out
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let route = self.nav.read(cx).current().clone();
        let waiting = self.store.read(cx).data().asks().count();
        let current = match &route {
            Route::Task { id, .. } => Some(id.clone()),
            _ => None,
        };
        let home = route == Route::Home;
        let tasks = self.tasks(current, cx);
        v_flex()
            .id("sidebar-list")
            .size_full()
            .p_2()
            .gap_1()
            .bg(Tone::Surface.hsla(cx))
            .child(Self::entry(
                "sidebar-home",
                t!("主页", "Home"),
                home,
                Route::Home,
                0,
                cx,
            ))
            .child(Self::entry(
                "sidebar-needs-you",
                t!("等你处理", "Needs you"),
                route == Route::NeedsYou,
                Route::NeedsYou,
                waiting,
                cx,
            ))
            .child(
                h_flex()
                    .mt_3()
                    .px_3()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(div().flex_1().child(t!("任务", "Tasks")))
                    .map(|h| {
                        let new = parts::secondary("sidebar-new", t!("+ 新任务", "+ New task"), cx)
                            .xsmall()
                            .on_click(|_, _, cx| nav::go(Route::NewTask, cx));
                        // On that page the tooltip lay over its box and said nothing new.
                        if route == Route::NewTask {
                            h.child(new)
                        } else {
                            h.child(parts::with_keys(
                                "sidebar-new-keys",
                                new,
                                t!("开一个新任务", "Start a new task"),
                                parts::key(crate::app::shell::KEYS[0]),
                            ))
                        }
                    }),
            )
            .child(tasks)
            .children(self.notice(cx))
            .child(Self::pages(&route, cx))
    }
}
