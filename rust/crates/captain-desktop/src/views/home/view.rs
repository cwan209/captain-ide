//! Home: the Needs-you cards first (what waits on the person), then the table of main tasks.
//! A click selects a row, a double click opens the task's page, a right click opens the same task
//! menu as the sidebar's.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Entity, Focusable as _, SharedString, Subscription,
    TestSupportExt as _, Window, div, px, relative,
};

use super::table::{self, TaskRow};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::ui::menu::{Menu, MenuExt as _, Pick};
use crate::ui::tone::Tone;
use crate::views::asks::view::Cards;
use crate::views::captain::view::CaptainPanel;
use crate::views::sidebar::menu::{self, Say};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::ui_menu;
use crate::{t, tf};

/// The page for `Route::Home`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Home::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Home {
    store: Entity<Store>,
    cards: Entity<Cards>,
    captain: Entity<CaptainPanel>,
    selected: Option<String>,
    /// How the last menu pick went: the text, and whether it failed.
    notice: Option<(String, bool)>,
    _subs: Vec<Subscription>,
}

impl Home {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        // Home opens ready for the cards' one-key answers.
        let cards = cx.new(|cx| Cards::new(None, cx));
        window.focus(&cards.read(cx).focus_handle(cx), cx);
        let captain = cx.new(|cx| CaptainPanel::new(window, cx));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            // "放大" gives Captain the whole page.
            cx.observe(&captain, |_, _, cx| cx.notify()),
            // Coming back to Home gives the cards the keys again.
            cx.observe_in(&nav::navigator(cx), window, |this, nav, window, cx| {
                if *nav.read(cx).current() == Route::Home {
                    window.focus(&this.cards.read(cx).focus_handle(cx), cx);
                }
            }),
        ];
        Self {
            store,
            cards,
            captain,
            selected: None,
            notice: None,
            _subs: subs,
        }
    }

    fn heading(text: String, cx: &App) -> impl IntoElement {
        div().text_sm().text_color(Tone::Muted.hsla(cx)).child(text)
    }

    /// Shows how a menu pick went, under the task table's heading.
    pub fn say(&mut self, text: String, failed: bool, cx: &mut Context<Self>) {
        self.notice = Some((text, failed));
        cx.notify();
    }

    fn notice(&self, cx: &App) -> Option<impl IntoElement> {
        self.notice.clone().map(|(text, err)| {
            div()
                .id("home-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_sm()
                .text_color(if err { Tone::Caution } else { Tone::Muted }.hsla(cx))
                .child(text)
        })
    }

    /// The sidebar's task menu for task `id`, and what a pick does.
    fn menu_for(&self, id: &str, cx: &mut Context<Self>) -> Option<(Rc<Menu>, Pick)> {
        let items = {
            let d = self.store.read(cx).data();
            ui_menu(d, d.node(id)?)
        };
        let this = cx.entity().downgrade();
        let say: Say = Rc::new(move |text, failed, cx| {
            let _ = this.update(cx, |h, cx| h.say(text, failed, cx));
        });
        let (store, id) = (self.store.clone(), id.to_owned());
        let pick: Pick = Rc::new(move |picked, window, cx| {
            if let Some(item) = Item::from_id(picked) {
                menu::pick(&say, &store, &id, item, window, cx);
            }
        });
        Some((Rc::new(items), pick))
    }

    fn row(&self, r: TaskRow, cx: &mut Context<Self>) -> AnyElement {
        let id = r.id.clone();
        let selected = self.selected.as_deref() == Some(id.as_str());
        let open = id.clone();
        let tree = id.clone();
        let progress = r.progress.map(|(done, total)| {
            let frac = f32::from(u16::try_from(done).unwrap_or(u16::MAX))
                / f32::from(u16::try_from(total.max(1)).unwrap_or(u16::MAX));
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(px(70.))
                        .h(px(4.))
                        .rounded_sm()
                        .bg(Tone::Border.hsla(cx))
                        .child(
                            div()
                                .h_full()
                                .w(relative(frac.min(1.0)))
                                .rounded_sm()
                                .bg(Tone::Muted.hsla(cx)),
                        ),
                )
                .child(div().text_xs().child(format!("{done}/{total}")))
        });
        let line = h_flex()
            .id(SharedString::from(format!("home-task-{id}")))
            .test_support()
            .aria_label(SharedString::from(format!("{} · {}", r.title, r.status)))
            .px_3()
            .py_2()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .when(selected, |s| s.bg(Tone::Selected.hsla(cx)))
            .on_click(cx.listener(move |this, ev: &gpui_kit::ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    nav::go(Route::task(open.clone()), cx);
                } else {
                    this.selected = Some(open.clone());
                    cx.notify();
                }
            }))
            .child(
                div()
                    .w(px(16.))
                    .text_color(r.state.tone().hsla(cx))
                    .child(r.state.shape()),
            )
            .child(div().flex_1().min_w(px(120.)).truncate().child(r.title))
            .child(
                div()
                    .w(px(170.))
                    .truncate()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(r.status),
            )
            .child(div().w(px(110.)).children(progress))
            .child(div().w(px(60.)).text_sm().child(r.cost))
            .child(
                div()
                    .w(px(80.))
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(r.activity),
            )
            .child(
                div()
                    .id(SharedString::from(format!("home-tree-{id}")))
                    .test_support()
                    .aria_label(t!("看树图", "Tree view"))
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .hover(|s| s.text_color(Tone::Text.hsla(cx)))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::go(Route::Tree { id: tree.clone() }, cx);
                    })
                    .child(t!("树图", "Tree")),
            );
        match self.menu_for(&id, cx) {
            Some((items, pick)) => line.captain_menu(items, pick).into_any_element(),
            None => line.into_any_element(),
        }
    }
}

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, waiting) = {
            let d = self.store.read(cx).data();
            (table::rows(d, now_s()), d.asks().count())
        };
        let empty = rows.is_empty();
        let rows: Vec<AnyElement> = rows.into_iter().map(|r| self.row(r, cx)).collect();
        let wide = self.captain.read(cx).wide;
        let captain = div()
            .h_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .when(wide, Styled::flex_1)
            .when(!wide, |d| d.w(px(440.)))
            .child(self.captain.clone());
        let main = v_flex()
            .id("home")
            .flex_1()
            .min_w_0()
            .h_full()
            .p_4()
            .gap_4()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap_2()
                    .child(Self::heading(
                        tf!("等你处理 · {waiting}", "Needs you · {waiting}"),
                        cx,
                    ))
                    .child(self.cards.clone()),
            )
            .child(
                v_flex()
                    .id("home-tasks")
                    .test_support()
                    .aria_label(t!("任务", "Tasks"))
                    .gap_1()
                    .child(Self::heading(
                        t!("任务（双击打开）", "Tasks (double-click to open)").to_owned(),
                        cx,
                    ))
                    .children(self.notice(cx))
                    .children(rows)
                    .when(empty, |l| {
                        l.child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(t!(
                            "还没有任务。点左边「+ 新任务」开始。",
                            "No tasks yet. Click “+ New task” on the left to start."
                        )))
                    }),
            );
        h_flex()
            .size_full()
            .when(!wide, |h| h.child(main))
            .child(captain)
    }
}
