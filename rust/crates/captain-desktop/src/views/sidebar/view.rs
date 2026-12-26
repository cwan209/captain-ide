//! The sidebar's GPUI view: Home, the main tasks (the current one
//! unfolded, #418; drawn in `tasks`), and 资料 / 连接器 / 归档 / 设置 at the bottom. A click on a
//! task opens its page; the triangle folds its tree. The selection follows the page shown, so
//! going to a task from anywhere unfolds its tree here, and one pill slides to its row. It is the
//! only task tree beside a task's terminal (Luke 12/21), so its rows carry the waits, progress
//! and cost the page's own list had.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, FontWeight, Pixels, Rems, ScrollHandle, SharedString, Size, Subscription,
    TestSupportExt as _, Window, canvas, div, px, rems, size,
};
use std::collections::HashMap;

use self::tasks::{Pill, Place};
use super::rows::Rows;
use super::unseen::Unseen;
use crate::app::nav::{self, Nav};
use crate::app::routes::Route;
use crate::store::Store;
use crate::ui::language::english;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::lessons::waiting;
use crate::views::library::{self, Shelf};
use crate::views::problem::was_offline;
use crate::views::settings::browser;
use crate::{t, tf};

mod tasks;

/// How long a menu pick's outcome stays under the tasks.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(6);
/// The app's bundled icons have none.
const HOUSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linejoin="round"><path d="M3 10.8 12 3l9 7.8V21h-6v-6H9v6H3z"/></svg>"##;
/// From the top: Home and the 任务 heading, which stay, then the tasks, which scroll.
/// Every length here is what it is at the normal text size; [`sized`] makes it follow the size the
/// person chose, so that a row still holds its text.
const HOME: f32 = 36.;
const HEADING: f32 = 42.;
const TASKS: f32 = HOME + HEADING;

/// The normal rem size.
const REM: f32 = 16.;

fn sized(length: f32) -> Rems {
    rems(length / REM)
}

/// How many times larger than normal the text is.
fn text_scale(window: &Window) -> f32 {
    f32::from(window.rem_size()) / REM
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Sidebar {
    store: Entity<Store>,
    nav: Entity<Nav>,
    rows: Rows,
    unseen: Unseen,
    /// The news the number of waiting lessons was last read for.
    lessons_at: Option<u64>,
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
    pill: Pill,
    /// The task of the page, and whether its row still has to be scrolled into view.
    on: Option<String>,
    reveal: bool,
    _subs: Vec<Subscription>,
}

/// Why the page of a task closed by itself.
fn closed(gone: &nav::Gone) -> String {
    let title = &gone.title;
    match &gone.into {
        Some(into) => tf!(
            "「{title}」并入了「{into}」，已转到那一页",
            "“{title}” was merged into “{into}”, which is open now"
        ),
        None => tf!(
            "「{title}」已被归档或删除，它的页面关了",
            "“{title}” was archived or deleted, so its page closed"
        ),
    }
}

/// The same with what the person was writing there.
fn lost_words(gone: &nav::Gone) -> Option<String> {
    let (title, w) = (&gone.title, gone.words.as_ref()?);
    Some(match &gone.into {
        Some(into) => tf!(
            "「{title}」并入了「{into}」，刚才写的没有存：{w}",
            "“{title}” was merged into “{into}”; what you wrote was not saved: {w}"
        ),
        None => tf!(
            "「{title}」已被归档或删除，刚才写的没有存：{w}",
            "“{title}” was archived or deleted; what you wrote was not saved: {w}"
        ),
    })
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (store, nav) = (nav::store(cx), nav::navigator(cx));
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                let data = store.read(cx).data();
                let on_a_task = matches!(this.nav.read(cx).current(), Route::Task { .. });
                for root in this.unseen.update(data) {
                    this.rows.grew(data, &root, on_a_task);
                }
                if (this.notice_about.as_ref()).is_some_and(|id| data.node(id).is_none()) {
                    this.notice_about = None;
                    this.notice = None;
                }
                if data.connected {
                    this.notice.take_if(|(text, _)| was_offline(text));
                    // Lessons have no topic: the daemon notes on the task that it read it.
                    let news = Some(data.news("task.logged"));
                    if news != this.lessons_at {
                        this.lessons_at = news;
                        waiting::load(cx);
                    }
                }
                cx.notify();
            }),
            cx.observe(&nav, |this, nav, cx| {
                if let Route::Task { id, .. } = nav.read(cx).current().clone() {
                    this.follow(&id, cx);
                }
                cx.notify();
            }),
            cx.observe_global::<waiting::Waiting>(|_, cx| cx.notify()),
            cx.subscribe(&nav, |this, _, gone: &nav::Gone, cx| {
                if let Some(text) = lost_words(gone) {
                    // Stays until it is closed: the only place that still has the words.
                    this.notice_about = None;
                    this.notice = Some((text, true));
                    cx.notify();
                    return;
                }
                this.say("", closed(gone), false, cx);
            }),
        ];
        crate::app::task_keys::follow(cx.entity().downgrade(), cx);
        let mut unseen = Unseen::default();
        unseen.update(store.read(cx).data());
        Self {
            store,
            nav,
            rows: Rows::default(),
            unseen,
            lessons_at: None,
            notice: None,
            notice_about: None,
            hovered: None,
            pressed: None,
            scroll: ScrollHandle::new(),
            // A first guess, so that the first frame is nearly right.
            room: size(px(crate::app::sidebar_width::DEFAULT - 16.), px(600.)),
            shares: HashMap::new(),
            pill: Pill::default(),
            on: None,
            reveal: false,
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
    /// Empty words take a waiting line away.
    pub fn say(&mut self, task: &str, text: String, failed: bool, cx: &mut Context<Self>) {
        self.notice_about = failed.then(|| task.to_owned());
        self.notice = (!text.is_empty()).then(|| (text.clone(), failed));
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
            if self.on.as_deref() != Some(id) {
                self.on = Some(id.to_owned());
                self.reveal = true;
            }
            let root = d.root_of(id).to_owned();
            self.unseen.seen(&root);
        }
    }

    /// Where the task in the next row opens, or in the one over it. From a page that is no task's,
    /// back to the task the person was on.
    #[must_use]
    pub fn beside(&self, down: bool, cx: &App) -> Option<Route> {
        let d = self.store.read(cx).data();
        let to = match self.nav.read(cx).current() {
            Route::Task { id, .. } => self.rows.beside(d, id, down)?,
            _ => self.rows.selected(d)?,
        };
        Some(Route::opening(d, &to.id))
    }

    /// The row over the tasks. The pill marks it on its page.
    fn home(cx: &App) -> impl IntoElement + use<> {
        let label = t!("主页", "Home");
        h_flex()
            .id("sidebar-home")
            .test_support()
            .aria_label(label)
            .h(sized(HOME))
            .px(sized(10.))
            .gap(sized(9.))
            .rounded_md()
            .cursor_pointer()
            .text_size(sized(14.))
            .font_weight(FontWeight::MEDIUM)
            .hover(|s| s.bg(Tone::Selected.hsla(cx).opacity(0.5)))
            .on_click(|_, _, cx| nav::go(Route::Home, cx))
            .child(Icon::default().data(HOUSE).size(sized(14.)))
            .child(label)
    }

    fn heading(route: &Route, cx: &App) -> impl IntoElement + use<> {
        h_flex()
            .h(sized(HEADING))
            .pt_3()
            .pl(sized(10.))
            .pr(sized(2.))
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(div().flex_1().child(t!("任务", "Tasks")))
            .map(|h| {
                let new = parts::secondary("sidebar-new", t!("+ 新任务", "+ New task"), cx)
                    .xsmall()
                    .on_click(|_, _, cx| nav::go(Route::NewTask, cx));
                // On that page the tooltip lay over its box and said nothing new.
                if *route == Route::NewTask {
                    h.child(new)
                } else {
                    h.child(parts::with_keys(
                        "sidebar-new-keys",
                        new,
                        t!("开一个新任务", "Start a new task"),
                        parts::key(crate::app::shell::KEYS[0]),
                    ))
                }
            })
    }

    /// The fixed pages under the task list, side by side; a second line only where they don't fit.
    fn pages(route: &Route, cx: &App) -> impl IntoElement {
        let page = |id: &'static str, label: SharedString, chosen: bool, to: Route| {
            h_flex()
                .id(id)
                .test_support()
                .aria_label(label.clone())
                .flex_grow(1.)
                .flex_shrink_0()
                .justify_center()
                .h(sized(34.))
                // The four English names stand in one row at the default width.
                .px(sized(if english() { 1. } else { 2. }))
                .rounded_md()
                .text_size(sized(13.))
                .cursor_pointer()
                .hover(|s| s.bg(Tone::Selected.hsla(cx).opacity(0.5)))
                .when(chosen, |r| r.bg(Tone::Selected.hsla(cx)))
                // Not in English: the bold name was too wide for the row, so the buttons moved
                // from under the pointer whenever a page opened.
                .when(chosen && !english(), |r| {
                    r.font_weight(FontWeight::SEMIBOLD)
                })
                .on_click(move |_, _, cx| nav::go(to.clone(), cx))
                .child(label)
        };
        let (library, shelf) = match waiting::count(cx) {
            0 => (library::name().into(), Shelf::Knowledge),
            // Straight to what waits.
            n => (format!("{} {n}", library::name()).into(), Shelf::Lessons),
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .pt_1()
            .child(page(
                "sidebar-library",
                library,
                Shelf::of(route).is_some(),
                shelf.route(),
            ))
            .child(page(
                "sidebar-connectors",
                t!("连接器", "Connectors").into(),
                *route == Route::Connectors,
                Route::Connectors,
            ))
            .child(page(
                "sidebar-archive",
                t!("归档", "Archive").into(),
                *route == Route::Archive,
                Route::Archive,
            ))
            .child(page(
                "sidebar-settings",
                t!("设置", "Settings").into(),
                *route == Route::Settings,
                Route::Settings,
            ))
    }

    /// Takes the room of the task list each time it is laid out, and draws again when it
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
        let tasks = self.tasks(&route, window, cx);
        let chosen = match &route {
            Route::Home => Some(("home".to_owned(), Place::new(0., HOME))),
            _ => tasks.chosen,
        };
        let pill = self.pill.draw(chosen, window, cx);
        v_flex()
            .id("sidebar-list")
            .size_full()
            .p_2()
            .gap_1()
            .bg(Tone::Surface.hsla(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    // Not in the list: it also slides between Home and a task.
                    .children(pill)
                    .child(Self::home(cx))
                    .child(Self::heading(&route, cx))
                    .child(
                        // By the same length as the pill, or the two round to different pixels.
                        div()
                            .absolute()
                            .top(sized(TASKS))
                            .bottom_0()
                            .left_0()
                            .w_full()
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
                                            .h(sized(tasks.height))
                                            .children(tasks.rows),
                                    ),
                            ),
                    ),
            )
            .children(self.notice(cx))
            .child(Self::pages(&route, cx))
    }
}
