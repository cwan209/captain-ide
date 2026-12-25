//! The window frame every page sits in: a title bar (Home, breadcrumb, connection state, the red
//! "等你处理 N"), the sidebar on the left and the current page. Page views are kept per slot so
//! going back does not rebuild them (a task page keeps its terminals); the oldest go first.
//! The edge between sidebar and page drags to resize the sidebar; the width is kept.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, ClickEvent, Div, Entity, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, SharedString, Subscription, Task, TestSupportExt as _, Window,
    div, px, rems,
};

use super::nav::{self, Nav};
use super::pages;
use super::routes::Route;
use super::safe_mode::SafeMode;
use super::sidebar_width;
use super::strip::{self, Strip};
use crate::store::Store;
use crate::term::pane::tell_cmd;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::asks::held;
use crate::views::asks::tray::{self, Tray};
use crate::views::between::Between;
use crate::views::check::watch::Watch;
use crate::views::home::beside::{self, Beside};
use crate::views::home::beside_width;
use crate::views::problems::shelf;
use crate::{t, tf};

/// Page views kept alive for back/forward.
const KEEP: usize = 8;
/// "3 min ago" is only right for a minute, and an app nobody touches draws nothing by itself.
const MINUTE: Duration = Duration::from_secs(60);

/// Where the tray of cards is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardsAt {
    Shut,
    Open,
    /// It gave its place to what stands beside the chat, and takes it again after.
    Tucked,
}

#[allow(missing_debug_implementations)] // holds views, which are not Debug
pub struct Frame {
    store: Entity<Store>,
    nav: Entity<Nav>,
    sidebar: AnyView,
    strip: Entity<Strip>,
    tray: Entity<Tray>,
    cards: CardsAt,
    /// What stands beside Captain's chat takes the tray's place.
    beside: Entity<Beside>,
    /// The tray had something to show when last looked at.
    trayful: bool,
    /// Permission cards seen so far: each opens the tray once.
    permissions: HashSet<String>,
    /// Cards that pages asked for so far.
    wants: usize,
    /// The page the tray was last set for.
    slot: String,
    /// Most recent last.
    pages: Vec<(String, AnyView)>,
    sidebar_w: f32,
    /// The sidebar's edge is being dragged.
    resizing: bool,
    safe_mode: Entity<SafeMode>,
    _subs: Vec<Subscription>,
    _minutes: Task<()>,
    _checks: Option<Entity<Watch>>,
    _between: Entity<Between>,
}

impl Frame {
    /// Needs `nav::install` to have run.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (store, nav) = (nav::store(cx), nav::navigator(cx));
        let problems = shelf::shelf(cx);
        let tray = cx.new(Tray::new);
        let answers = held::answers(cx);
        let beside = beside::beside(cx);
        let subs = vec![
            cx.observe_in(&tray, window, |this, _, window, cx| this.look(window, cx)),
            cx.subscribe_in(&tray, window, |this, _, _: &tray::Closed, _, cx| {
                this.set_tray(false, cx);
            }),
            cx.observe_in(&answers, window, |this, answers, window, cx| {
                // A page points at a card (`held::show`).
                let wants = answers.read(cx).wants;
                if std::mem::replace(&mut this.wants, wants) != wants {
                    this.turn_to_tray(window, cx);
                }
            }),
            cx.observe_in(&beside, window, |this, _, window, cx| {
                if !this.room_beside(window, cx) {
                    if this.cards == CardsAt::Open {
                        this.cards = CardsAt::Tucked;
                        cx.notify();
                    }
                } else if this.cards == CardsAt::Tucked {
                    this.set_tray(this.trayful && this.opens_itself(window, cx), cx);
                }
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&problems, |_, _, cx| cx.notify()),
            cx.observe_in(&nav, window, |this, _, window, cx| this.show(window, cx)),
            cx.observe_global_in::<crate::ui::language::Switched>(window, |this, window, cx| {
                this.rebuild(window, cx);
            }),
        ];
        let sidebar = pages::sidebar(window, cx);
        let safe_mode = cx.new(|_| SafeMode::new(store.clone()));
        let live = store.read(cx).is_live();
        let checks = live.then(|| cx.new(|cx| Watch::new(store.clone(), cx)));
        let between = cx.new(|cx| Between::new(store.clone(), cx));
        let mut this = Self {
            _between: between,
            store,
            nav,
            sidebar,
            strip: strip::strip(cx),
            tray,
            cards: CardsAt::Shut,
            beside,
            trayful: false,
            permissions: HashSet::new(),
            wants: answers.read(cx).wants,
            slot: String::new(),
            pages: Vec::new(),
            sidebar_w: cx
                .try_global::<sidebar_width::File>()
                .map_or(sidebar_width::DEFAULT, |f| sidebar_width::load(&f.0)),
            resizing: false,
            safe_mode,
            _subs: subs,
            _minutes: cx.spawn_in(window, async move |_, cx| {
                loop {
                    cx.background_executor().timer(MINUTE).await;
                    if cx.update(|window, _| window.refresh()).is_err() {
                        return;
                    }
                }
            }),
            _checks: checks,
        };
        this.show(window, cx);
        this
    }

    /// The language changed: placeholders, rendered plans and other text a view built once are in
    /// the old one, so every view is built again. A task page's terminals attach again, as after
    /// going back to it; switching language is rare enough for that.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = pages::sidebar(window, cx);
        self.pages.clear();
        self.tray.update(cx, |t, cx| t.say_again(window, cx));
        self.show(window, cx);
    }

    /// Makes sure the current route's page view exists and is the newest.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.nav.read(cx).current().clone();
        let slot = route.slot();
        let view = match self.pages.iter().position(|(s, _)| *s == slot) {
            Some(i) => self.pages.remove(i).1,
            None => pages::page(&route, window, cx),
        };
        self.pages.push((slot.clone(), view));
        if self.pages.len() > KEEP {
            self.pages.remove(0);
        }
        // Another tab of the same task leaves the tray as it is.
        if std::mem::replace(&mut self.slot, slot) != self.slot {
            self.trayful = self.tray.read(cx).shows(cx);
            self.new_permission(cx);
            let open = self.trayful && self.opens_itself(window, cx);
            self.set_tray(open, cx);
            if self.trayful && !self.room_beside(window, cx) {
                self.cards = CardsAt::Tucked;
            }
        }
        cx.notify();
    }

    /// Home shows what waits without being asked, where there is room for it beside the chat.
    fn opens_itself(&self, window: &Window, cx: &App) -> bool {
        *self.nav.read(cx).current() == Route::Home
            && window.viewport_size().width >= px(tray::NARROW)
            && self.room_beside(window, cx)
    }

    /// Nothing stands beside the chat on screen, or the cards have room next to it.
    fn room_beside(&self, window: &Window, cx: &App) -> bool {
        let tray = f32::from(rems(tray::WIDTH / 16.).to_pixels(window.rem_size()));
        let rest = f32::from(window.viewport_size().width) - self.sidebar_w - tray;
        let open = self.beside.read(cx).is_open() && *self.nav.read(cx).current() == Route::Home;
        !open || beside_width::roomy_with_cards(rest)
    }

    fn tray_open(&self) -> bool {
        self.cards == CardsAt::Open
    }

    fn set_tray(&mut self, open: bool, cx: &mut Context<Self>) {
        let to = if open { CardsAt::Open } else { CardsAt::Shut };
        let was = std::mem::replace(&mut self.cards, to);
        if open && was != CardsAt::Open {
            self.tray.update(cx, Tray::open);
        }
        cx.notify();
    }

    /// The person asked for the cards.
    fn turn_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tray(true, cx);
        self.tray.update(cx, |t, cx| t.turn(window, cx));
    }

    /// A permission card that was not there before.
    fn new_permission(&mut self, cx: &App) -> Option<String> {
        let now = self.tray.read(cx).permissions(cx);
        let new = now.iter().find(|id| !self.permissions.contains(*id));
        let new = new.cloned();
        self.permissions.extend(now);
        new
    }

    /// The cards changed. The first one to come while Home is open opens the tray, and so does each
    /// permission: its agent stands still, and behind other cards nobody saw it (Luke 12/24). It
    /// never closes by itself, or it would go from under the person's hands with the last answer.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.tray.read(cx).shows(cx);
        let first = now && !std::mem::replace(&mut self.trayful, now);
        let permission = self.new_permission(cx).filter(|_| !self.tray_open());
        let came = first || permission.is_some();
        if came && !self.tray_open() && self.opens_itself(window, cx) {
            // The keyboard stays where it is: what is being typed answers no card.
            self.set_tray(true, cx);
            if let Some(id) = permission {
                self.tray.update(cx, |t, cx| t.point_at(id, cx));
            }
        } else if came && !self.tray_open() && !self.room_beside(window, cx) {
            self.cards = CardsAt::Tucked;
        }
        cx.notify();
    }

    /// A key the page let through goes to the open tray.
    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.tray_open() {
            let tray = self.tray.clone();
            tray.update(cx, |t, cx| t.key(ev, window, cx));
        }
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.store.read(cx).data();
        let route = self.nav.read(cx).current().clone();
        let mut crumbs = route.crumbs(data);
        // A wiki page's last crumb is its title once the page has been read.
        if let (Route::Wiki { slug: Some(s) }, Some(last)) = (&route, crumbs.last_mut())
            && let Some(t) = crate::views::wiki::view::Titles::of(s, cx)
        {
            last.0 = if t.chars().count() > 24 {
                format!("{}…", t.chars().take(24).collect::<String>())
            } else {
                t
            };
        }
        let waiting = held::waiting(data, cx);
        let offline = if !data.connected {
            Some(crate::store::notice::offline(data.error.as_deref()))
        } else if self.store.read(cx).silent() {
            Some(crate::store::notice::silent())
        } else {
            None
        };
        let mut bar = h_flex().id("title-bar").size_full().pr_3().gap_2();
        bar = bar.child(path(crumbs, cx));
        if let Some((note, detail)) = offline {
            bar = bar.child(
                div()
                    .id("connection")
                    .test_support()
                    .aria_label(SharedString::from(note.clone()))
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(note)
                    // The daemon's own words, for whoever needs to dig.
                    .when_some(detail, |d, detail| {
                        d.tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
                    }),
            );
        }
        if data.connected && data.restart.is_some() {
            bar = bar.child(self.safe_mode.clone());
        }
        if let Some(note) = crate::store::notice::outdated(
            captain_client::env::COMPILED_BUILD_HASH,
            data.daemon_build.as_deref(),
        ) {
            bar = bar.child(parts::secondary("outdated", note, cx).on_click(|_, _, cx| {
                let reopen = |cx: &mut App| {
                    let env = captain_client::Env::from_process();
                    if crate::store::start::reopen_after_quit(&env).is_ok() {
                        cx.quit();
                    }
                };
                crate::views::home::quit::ask_first(reopen, cx);
            }));
        }
        bar = bar.child(
            div()
                .id("bar-buttons")
                .flex_none()
                .child(shelf::buttons(cx))
                .on_click(|_, _, cx| cx.stop_propagation()),
        );
        bar = bar.child(self.needs_you(waiting, cx));
        // The app's own bar is the window's title bar: macOS keeps only its traffic lights,
        // drawn over the bar's left padding (`TitleBar::title_bar_options` in `app::main`).
        // The kit's bar grows with its content; laid over a box of its own, ours has the
        // window's width and no more.
        let bar = bar.absolute().top_0().left_0();
        // As tall as the kit's, taller with larger text: its buttons hung out below.
        TitleBar::new()
            .h(rems(34. / 16.))
            .min_h(px(34.))
            .child(div().relative().size_full().child(bar))
    }
}

impl Frame {
    /// Opens and closes the tray. Amber only here: it is the one thing on the bar that waits on
    /// the person.
    fn needs_you(&self, waiting: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (label, tone) = if waiting > 0 {
            let label = tf!("等你处理 {waiting}", "Needs you {waiting}");
            (label, Tone::Waiting)
        } else {
            // Grey: nobody stands still for them. "Nothing needs you" over six PRs that only
            // waited for the person was wrong all the same (real Claude, 12/25).
            let label = match self.tray.clone().update(cx, |t, cx| t.to_review(cx)) {
                0 => t!("没有等你的事", "Nothing needs you").to_owned(),
                1 => t!("1 个 PR 等你看", "1 PR to review").to_owned(),
                n => tf!("{n} 个 PR 等你看", "{n} PRs to review"),
            };
            (label, Tone::Muted)
        };
        div()
            .id("needs-you")
            .test_support()
            .aria_label(SharedString::from(label.clone()))
            .aria_expanded(self.tray_open())
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .text_color(tone.hsla(cx))
            .border_1()
            .border_color(if waiting > 0 { tone } else { Tone::Border }.hsla(cx))
            .when(self.tray_open(), |d| d.bg(Tone::Selected.hsla(cx)))
            .child(label)
            // Taken here so a press with a little drift is a click, not a window move.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            // The click ends here, see `press`; the second of two quick ones is not a press of its own.
            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if ev.click_count() == 1 {
                    if this.tray_open() {
                        this.set_tray(false, cx);
                    } else {
                        this.turn_to_tray(window, cx);
                    }
                }
            }))
    }
}

/// The path to this page. It gives way, not what is right of it: a long title pushed 等你处理 out
/// of a narrow window (exploratory test 12/22).
fn path(crumbs: Vec<(String, Route)>, cx: &App) -> Div {
    let last = crumbs.len().saturating_sub(1);
    let mut path = h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .gap_2()
        .child(parts::with_keys(
            "home-keys",
            parts::quiet("home", t!("主页", "Home")).on_click(press(Route::Home)),
            t!("回到主页", "Back to Home"),
            parts::key(nav::KEYS[0]),
        ));
    for (i, (label, to)) in crumbs.into_iter().enumerate().skip(1) {
        path = path.child(div().text_color(Tone::Muted.hsla(cx)).child("›"));
        let id = SharedString::from(format!("crumb-{i}"));
        path = path.child(if i == last {
            div()
                .id(id)
                .test_support()
                .aria_label(SharedString::from(label.clone()))
                .min_w_0()
                .truncate()
                .tooltip(parts::whole(label.clone()))
                .child(label)
                .into_any_element()
        } else {
            parts::quiet(id, short(&label))
                .accessibility_label(label)
                .on_click(press(to))
                .into_any_element()
        });
    }
    path
}

/// Goes to a page from the bar. The click ends here: two quick ones on 主页 were a double click on
/// the title bar, which filled the screen with the window (Mac mini 12/23).
fn press(to: Route) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, _, cx| {
        cx.stop_propagation();
        nav::go(to.clone(), cx);
    }
}

/// A parent's title in the path: enough to know it by.
fn short(title: &str) -> String {
    const MAX: usize = 16;
    if title.chars().count() <= MAX {
        return title.to_owned();
    }
    format!("{}…", title.chars().take(MAX).collect::<String>())
}

impl Frame {
    /// A grab strip over the sidebar's right border. Laid over it rather than beside it, so the
    /// page keeps its place and width.
    fn edge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("sidebar-edge")
            .test_support()
            .aria_label(t!("拖动调整侧栏宽度", "Drag to resize the sidebar"))
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-3.))
            .w(px(6.))
            .cursor_col_resize()
            .when(self.resizing, |d| d.bg(Tone::Focus.hsla(cx)))
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.resizing = true;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn drag_edge(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.resizing {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            // Let go outside the window or on the title bar.
            self.end_resize(cx);
            return;
        }
        // The sidebar starts at the window's left edge.
        let w = sidebar_width::clamp(f32::from(ev.position.x));
        if (w - self.sidebar_w).abs() >= 1.0 {
            self.sidebar_w = w;
            cx.notify();
        }
    }

    fn drop_edge(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.end_resize(cx);
    }

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.resizing) {
            return;
        }
        if let Some(f) = cx.try_global::<sidebar_width::File>() {
            sidebar_width::save(&f.0, self.sidebar_w);
        }
        cx.notify();
    }
}

impl Render for Frame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let over = !self.room_beside(window, cx);
        self.tray.update(cx, |t, _| t.over = over);
        let page = self.pages.last().map(|(_, v)| v.clone());
        // That page is the cards already.
        let tray = self.tray_open() && self.slot != Route::NeedsYou.slot();
        tell_cmd(v_flex().id("frame"))
            .relative()
            .size_full()
            .on_key_down(cx.listener(Self::key_down))
            .bg(Tone::Background.hsla(cx))
            .text_color(Tone::Text.hsla(cx))
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .id("frame-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    // Window-wide while dragging, so the pointer can outrun the thin edge.
                    .on_mouse_move(cx.listener(Self::drag_edge))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::drop_edge))
                    .child(
                        div()
                            .id("sidebar")
                            .test_support()
                            .relative()
                            .w(px(self.sidebar_w))
                            .flex_none()
                            .h_full()
                            .border_r_1()
                            .border_color(Tone::Border.hsla(cx))
                            .child(self.sidebar.clone())
                            .child(self.edge(cx)),
                    )
                    .child(div().id("page").flex_1().min_w_0().h_full().children(page))
                    .when(tray, |b| b.child(self.tray.clone())),
            )
            // Beside the tray, not over it: a failure lay on the open card's buttons (12/23).
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .when(tray, |d| d.right(rems(tray::WIDTH / 16.)))
                    .child(self.strip.clone()),
            )
    }
}
