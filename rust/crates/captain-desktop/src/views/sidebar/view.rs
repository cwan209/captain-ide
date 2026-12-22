//! The sidebar's GPUI view: Home, Needs you with its red count, the main tasks (the current one
//! unfolded, #418), t!("+ 新任务", "+ New task"), and 资料 / 连接器 / 归档 at the bottom. A click on a task opens its
//! page; the triangle folds its tree. The selection follows the page shown, so going to a task
//! from anywhere unfolds its tree here. It is the only task tree beside a task's terminal (Luke
//! 12/21), so its rows carry the waits, progress and cost the page's own list had.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, Pixels, ScrollHandle, SharedString, Size, Subscription,
    TestSupportExt as _, Window, canvas, div, px, size,
};
use std::collections::HashMap;

use super::rows::Rows;
use super::unseen::Unseen;
use crate::app::nav::{self, Nav};
use crate::app::routes::Route;
use crate::store::Store;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::library::{self, Shelf};
use crate::views::problem::was_offline;
use crate::views::settings::browser;

mod tasks;

/// How long a menu pick's outcome stays under the tasks.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);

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
    scroll: ScrollHandle,
    /// The room the task list has, as last laid out.
    room: Size<Pixels>,
    /// How far each tree on screen is open, 0 to 1, as last drawn.
    shares: HashMap<String, f32>,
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
                if let Route::Task { id, .. } | Route::Tree { id } = nav.read(cx).current().clone()
                {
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
            scroll: ScrollHandle::new(),
            // A first guess, so that the first frame is nearly right.
            room: size(px(crate::app::sidebar_width::DEFAULT - 16.), px(600.)),
            shares: HashMap::new(),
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
            self.rows.go(d, id);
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

    /// Takes the room of the scrolled part each time it is laid out, and draws again when it
    /// changed: how many lines a title needs and which rows are in view depend on it.
    fn measured(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (this, before) = (cx.entity().downgrade(), self.room);
        canvas(
            move |bounds, window, cx| {
                if bounds.size != before {
                    // A redraw asked for while drawing is dropped.
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.room = bounds.size;
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let route = self.nav.read(cx).current().clone();
        let waiting = self.store.read(cx).data().asks().count();
        let home = route == Route::Home;
        let tasks = self.tasks(&route, window, cx);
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
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.measured(cx))
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(tasks.height))
                                    .children(tasks.rows),
                            ),
                    ),
            )
            .children(self.notice(cx))
            .child(Self::pages(&route, cx))
    }
}
