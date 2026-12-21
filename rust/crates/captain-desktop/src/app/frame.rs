//! The window frame every page sits in: a title bar (Home, breadcrumb, connection state, the red
//! "等你处理 N"), the sidebar on the left and the current page. Page views are kept per slot so
//! going back does not rebuild them (a task page keeps its terminals); the oldest go first.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, Entity, MouseButton, SharedString, Subscription, TestSupportExt as _, Window, div, px,
};

use super::nav::{self, Nav};
use super::pages;
use super::routes::Route;
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Page views kept alive for back/forward.
const KEEP: usize = 8;

#[allow(missing_debug_implementations)] // holds views, which are not Debug
pub struct Frame {
    store: Entity<Store>,
    nav: Entity<Nav>,
    sidebar: AnyView,
    /// Most recent last.
    pages: Vec<(String, AnyView)>,
    _subs: Vec<Subscription>,
}

impl Frame {
    /// Needs `nav::install` to have run.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (store, nav) = (nav::store(cx), nav::navigator(cx));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe_in(&nav, window, |this, _, window, cx| this.show(window, cx)),
            cx.observe_global_in::<crate::ui::language::Switched>(window, |this, window, cx| {
                this.rebuild(window, cx);
            }),
        ];
        let sidebar = pages::sidebar(window, cx);
        let mut this = Self {
            store,
            nav,
            sidebar,
            pages: Vec::new(),
            _subs: subs,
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
        self.pages.push((slot, view));
        if self.pages.len() > KEEP {
            self.pages.remove(0);
        }
        cx.notify();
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
        let waiting = data.asks().count();
        let offline =
            (!data.connected).then(|| crate::store::notice::offline(data.error.as_deref()));
        let last = crumbs.len().saturating_sub(1);
        let mut bar = h_flex()
            .id("title-bar")
            .w_full()
            .h_full()
            .pr_3()
            .gap_2()
            .child(
                Button::new("home")
                    .ghost()
                    .label(t!("主页", "Home"))
                    .tooltip(t!("主页 ⌘0", "Home ⌘0"))
                    .on_click(|_, _, cx| nav::go(Route::Home, cx)),
            );
        for (i, (label, to)) in crumbs.into_iter().enumerate().skip(1) {
            bar = bar.child(div().text_color(Tone::Muted.hsla(cx)).child("›"));
            let id = SharedString::from(format!("crumb-{i}"));
            bar = bar.child(if i == last {
                div()
                    .id(id)
                    .test_support()
                    .aria_label(SharedString::from(label.clone()))
                    .child(label)
                    .into_any_element()
            } else {
                Button::new(id)
                    .ghost()
                    .label(label)
                    .on_click(move |_, _, cx| nav::go(to.clone(), cx))
                    .into_any_element()
            });
        }
        bar = bar.child(div().flex_1());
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
        if waiting > 0 {
            // Red only here: it is the one thing on the bar that waits on the person.
            let label = tf!("等你处理 {waiting}", "Needs you {waiting}");
            bar = bar.child(
                div()
                    .id("needs-you")
                    .test_support()
                    .aria_label(SharedString::from(label.clone()))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(Tone::NeedsYou.hsla(cx))
                    .border_1()
                    .border_color(Tone::NeedsYou.hsla(cx))
                    .child(label)
                    // Taken here so a press with a little drift is a click, not a window move.
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(|_, _, cx| nav::go(Route::NeedsYou, cx)),
            );
        }
        // The app's own bar is the window's title bar: macOS keeps only its traffic lights,
        // drawn over the bar's left padding (`TitleBar::title_bar_options` in `app::main`).
        TitleBar::new().child(bar)
    }
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.pages.last().map(|(_, v)| v.clone());
        v_flex()
            .id("frame")
            .size_full()
            .bg(Tone::Background.hsla(cx))
            .text_color(Tone::Text.hsla(cx))
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("sidebar")
                            .w(px(240.))
                            .h_full()
                            .border_r_1()
                            .border_color(Tone::Border.hsla(cx))
                            .child(self.sidebar.clone()),
                    )
                    .child(div().id("page").flex_1().min_w_0().h_full().children(page)),
            )
    }
}
