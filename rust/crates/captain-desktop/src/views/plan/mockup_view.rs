//! The mockup of a plan's pages (`mockup.rs`): under the goal a card with the name of each page, and
//! a click shows that page large, in place of the text, with the comments beside it. Large only: the
//! system's web view does not scroll with a list around it.

use std::path::PathBuf;
use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, TestSupportExt as _,
    Window, div, px,
};
use serde_json::json;

use super::anchor::Quote;
use super::compose::About;
use super::data::Field;
use super::document::Row;
use super::mockup::{Mockup, Spot, look, shown};
use super::page::PlanPage;
use super::parts::Decision;
use super::parts_view::card;
use crate::app::nav;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::web::view::{Pick, WebView, browser};

/// How wide the page is laid out: the two that the plan's writer was told to look at.
const PHONE: u32 = 390;
const DESKTOP: u32 = 1280;

/// The mockup shown large.
#[derive(Default)]
#[allow(missing_debug_implementations)] // holds a view of the system's
pub(super) struct Open {
    /// The page on show, as its address (`#home`). `None`: the plan's text shows.
    at: Option<String>,
    phone: bool,
    /// The hash of the file that `view` shows.
    of: Option<String>,
    view: Option<Entity<WebView>>,
    /// Hears when a link in the mockup leads to another page.
    seen: Option<Subscription>,
    /// Hears which element was clicked while a comment on a page is written.
    picked: Option<Subscription>,
    failed: Option<String>,
}

impl PlanPage {
    /// The card's row, on a plan that has a mockup or says why not.
    pub(super) fn mockup_row(&self) -> Option<Row> {
        let m = self.data.doc.as_ref()?.plan.as_ref()?.mockup.as_ref()?;
        (shown(&self.data).is_some() || m.without.is_some()).then_some(Row::Mockup)
    }

    pub(super) fn mockup_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = (self.data.doc.as_ref())
            .and_then(|d| d.plan.as_ref()?.mockup.clone())
            .unwrap_or_default();
        if let Some(why) = m.without {
            return div()
                .id("plan-mockup-without")
                .test_support()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(crate::tf!("没有 mockup：{why}", "No mockup: {why}"))
                .into_any_element();
        }
        let pages = m.pages.into_iter().enumerate().map(|(i, page)| {
            parts::secondary(
                SharedString::from(format!("plan-mockup-{i}")),
                page.title,
                cx,
            )
            .on_click(cx.listener(move |p, _, _, cx| p.look_at(&page.at, cx)))
        });
        let pages: Vec<_> = pages.collect();
        card(cx)
            .id("plan-mockup")
            .test_support()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("做出来的样子", "How it will look")),
            )
            .child(h_flex().flex_wrap().gap_2().children(pages))
            .into_any_element()
    }

    /// Shows the page `at` large.
    pub(super) fn look_at(&mut self, at: &str, cx: &mut Context<Self>) {
        self.mockup.at = Some(at.to_owned());
        self.follow_mockup(cx);
        self.show_page(cx);
        self.aim(cx);
        cx.notify();
    }

    pub(super) fn look_away(&mut self, cx: &mut Context<Self>) {
        self.mockup.at = None;
        self.mockup_picks(cx);
        cx.notify();
    }

    /// The leader may have set another mockup while the person looks at one.
    pub(super) fn follow_mockup(&mut self, cx: &mut Context<Self>) {
        if self.mockup.at.is_none() {
            return;
        }
        let Some(hash) = shown(&self.data).and_then(|m| m.hash.clone()) else {
            return;
        };
        if self.mockup.of.as_ref() == Some(&hash) {
            return;
        }
        self.mockup.of = Some(hash.clone());
        let params = json!({"id": self.data.root_id, "hash": hash});
        let store = self.store.read(cx);
        let reply = store.call("plan.mockupFile", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            let _ = this.update(cx, |p, cx| {
                if p.mockup.of.as_ref() != Some(&hash) {
                    return;
                }
                let file = r.map(|v| v["path"].as_str().map(PathBuf::from));
                match file {
                    Ok(Some(file)) => {
                        let now = nav::navigator(cx).read(cx).current().clone();
                        let here = move |cx: &App| *nav::navigator(cx).read(cx).current() == now;
                        p.mockup.failed = None;
                        p.show_in(WebView::new(file, Rc::new(here), cx), cx);
                    }
                    Ok(None) => p.mockup_failed(String::new()),
                    Err(e) => p.mockup_failed(crate::views::problem::reason(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A comment is on the page the person is at, also when a link in the mockup led there.
    pub(super) fn page_moved(&mut self, view: &Entity<WebView>, cx: &mut Context<Self>) {
        let Some(m) = shown(&self.data) else { return };
        let at = match view.read(cx).at() {
            // The top of the file: its first page.
            "" => m.pages.first().map(|p| p.at.clone()),
            at => Some(at.to_owned()),
        };
        if self.mockup.at.is_some() && self.mockup.at != at {
            self.mockup.at = at;
            self.aim(cx);
            cx.notify();
        }
    }

    pub(super) fn show_in(&mut self, view: Entity<WebView>, cx: &mut Context<Self>) {
        self.mockup.seen = Some(cx.observe(&view, |p, v, cx| p.page_moved(&v, cx)));
        // It heard the file before.
        self.mockup.picked = None;
        self.mockup.view = Some(view);
        self.show_page(cx);
    }

    /// The next look asks for the file again.
    fn mockup_failed(&mut self, why: String) {
        self.mockup.of = None;
        self.mockup.view = None;
        self.mockup.failed = Some(why);
    }

    fn show_page(&self, cx: &mut Context<Self>) {
        let (Some(view), Some(at)) = (&self.mockup.view, &self.mockup.at) else {
            return;
        };
        let width = if self.mockup.phone { PHONE } else { DESKTOP };
        view.update(cx, |v, cx| v.show(at, width, cx));
    }

    /// Beside an option that a page shows: that page.
    pub(super) fn see_button(
        &self,
        i: usize,
        k: usize,
        d: &Decision,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = d.sides().get(k)?.page?.to_owned();
        shown(&self.data)?.pages.iter().find(|p| p.at == at)?;
        let id = SharedString::from(format!("plan-see-{i}-{k}"));
        Some(
            parts::secondary(id, t!("看样子", "See it"), cx)
                .xsmall()
                .flex_none()
                .on_click(cx.listener(move |p, _, _, cx| p.look_at(&at, cx)))
                .into_any_element(),
        )
    }

    /// The page on show, large, in place of the text.
    pub(super) fn mockup_large(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.mockup.at.as_ref()?;
        let m = shown(&self.data)?.clone();
        let body = match (&self.mockup.view, &self.mockup.failed) {
            (Some(view), _) => div()
                .h_full()
                .map(|d| {
                    if self.mockup.phone {
                        #[allow(clippy::cast_precision_loss)] // 390
                        d.w(px(PHONE as f32))
                    } else {
                        d.w_full()
                    }
                })
                .child(view.clone())
                .into_any_element(),
            (None, Some(why)) => {
                let text = crate::tf!("读不到 mockup：{why}", "Can't read the mockup: {why}");
                div().p_6().child(text).into_any_element()
            }
            (None, None) => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("读取中…", "Loading…"))
                .into_any_element(),
        };
        Some(
            v_flex()
                .id("plan-mockup-large")
                .test_support()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.mockup_bar(&m, at, cx))
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .justify_center()
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn mockup_bar(&self, m: &Mockup, at: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        // Buttons and not a strip: with many pages they wrap, and a strip was cut off (Mac 12/25). None is
        // on where a link led to a page that the leader did not name.
        let pages = m.pages.iter().enumerate().map(|(i, page)| {
            let id = SharedString::from(format!("plan-mockup-page-{i}"));
            let to = page.at.clone();
            parts::choice(id, page.title.clone(), page.at == at, cx)
                .small()
                .on_click(cx.listener(move |p, _, _, cx| p.look_at(&to, cx)))
        });
        let pages: Vec<_> = pages.collect();
        let widths = [t!("电脑", "Desktop"), t!("手机", "Phone")];
        let resize = move |i: usize, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |p, cx| {
                p.mockup.phone = i == 1;
                p.show_page(cx);
                cx.notify();
            });
        };
        let out = (self.mockup.view.as_ref()).map(|v| v.read(cx));
        let out = out.filter(|v| v.stopped()).map(|v| v.file().to_owned());
        h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                parts::secondary("plan-mockup-back", t!("← 计划", "← Plan"), cx)
                    .on_click(cx.listener(|p, _, _, cx| p.look_away(cx))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1()
                    .children(pages)
                    .children(self.pick_look(at, cx)),
            )
            .child(parts::segmented(
                "plan-mockup-width",
                widths,
                usize::from(self.mockup.phone),
                resize,
            ))
            .child(self.comment_button(cx))
            .children(out.map(|f| browser(f, cx)))
    }

    /// Picks the option that the page on show is of, as in the comparison (`compare.rs`).
    fn pick_look(&self, at: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let parts = self.parts().filter(|_| self.can_pick())?;
        let l = look(parts, at)?;
        let d = parts.decisions.get(l.decision)?.clone();
        let on = self.picked(&d) == l.side;
        let label = if on {
            t!("✓ 已选", "✓ Picked")
        } else {
            t!("选这个", "Pick this")
        };
        Some(
            parts::choice("plan-mockup-pick", label, on, cx)
                .on_click(cx.listener(move |p, _, _, cx| p.pick(&d, l.side, cx)))
                .into_any_element(),
        )
    }

    /// Writes about the page on show; from then on a click in it says which part is meant.
    fn comment_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = self.on_mockup();
        parts::choice("plan-mockup-comment", t!("评论", "Comment"), on, cx).on_click(cx.listener(
            move |p, _, window, cx| {
                if on {
                    p.let_go(cx);
                    return;
                }
                p.mockup.picked = p.mockup.view.clone().map(|v| {
                    cx.subscribe_in(&v, window, |p, _, pick: &Pick, window, cx| {
                        p.spot_clicked(pick, window, cx);
                    })
                });
                let about = p.on_this_page().map(About::Quote);
                p.write_about(about, window, cx);
            },
        ))
    }

    /// What to do while a click would pick, until one did. Said in the comment box: a longer button
    /// moved the page under the pointer (Mac 12/25).
    pub(super) fn pick_hint(&self, cx: &App) -> Option<&'static str> {
        let whole = matches!(&self.about, Some(About::Quote(q))
            if q.spot.as_ref().is_some_and(|s| s.at.is_none()));
        let view = self.mockup.view.as_ref()?.read(cx);
        (whole && view.picking() && !view.stopped()).then(|| {
            t!(
                "想说某一处，就在页面上点它",
                "To point at a part of the page, click it"
            )
        })
    }

    /// The comment that is being written is on the mockup.
    fn on_mockup(&self) -> bool {
        matches!(&self.about, Some(About::Quote(q)) if q.spot.is_some())
    }

    /// The comment is about the element that was clicked.
    pub(super) fn spot_clicked(
        &mut self,
        pick: &Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut quote) = self.on_this_page() else {
            return;
        };
        quote.quote.clone_from(&pick.text);
        if let Some(spot) = &mut quote.spot {
            spot.at = Some(pick.at.clone());
            (spot.x, spot.y) = (Some(pick.x), Some(pick.y));
        }
        self.write_about(Some(About::Quote(quote)), window, cx);
    }

    /// A click in the page picks only while a comment on it is written; else the page works.
    pub(super) fn mockup_picks(&self, cx: &mut Context<Self>) {
        let on = self.mockup.at.is_some() && self.mockup.picked.is_some() && self.on_mockup();
        if let Some(view) = self.mockup.view.clone()
            && view.read(cx).picking() != on
        {
            view.update(cx, |v, cx| v.pick(on, cx));
        }
    }

    /// A comment on a whole page goes along to the page that is shown now.
    fn aim(&mut self, cx: &mut Context<Self>) {
        let whole = matches!(&self.about, Some(About::Quote(q))
            if q.spot.as_ref().is_some_and(|s| s.at.is_none()));
        if whole && let Some(quote) = self.on_this_page() {
            self.set_about(Some(About::Quote(quote)), cx);
        }
    }

    /// What a comment on the whole page on show is about.
    fn on_this_page(&self) -> Option<Quote> {
        Some(Quote {
            task_id: self.data.root_id.clone(),
            field: Field::Mockup,
            quote: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            spot: Some(Spot {
                page: self.mockup.at.clone()?,
                hash: shown(&self.data)?.hash.clone(),
                width: Some(if self.mockup.phone { PHONE } else { DESKTOP }),
                ..Spot::default()
            }),
        })
    }

    /// A comment on the mockup that is opened shows what it is on.
    pub(super) fn show_spot(&mut self, thread: &str, cx: &mut Context<Self>) {
        let spot = (self.data.threads.iter())
            .find(|t| t.id == thread)
            .and_then(|t| t.spot.clone());
        if let Some(spot) = spot {
            if let Some(width) = spot.width {
                self.mockup.phone = width < 700;
            }
            self.look_at(&spot.page, cx);
        } else {
            self.look_away(cx);
        }
    }
}
