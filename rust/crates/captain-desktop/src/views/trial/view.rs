//! Drawing the 评测 tab: the outcome and its actions first, then the versions side by side, the
//! comparison. Only a passed verdict is green; partial, failed and over-cap read
//! as caution; nothing here is the needs-you red.

use gpui_kit::base::Disableable as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, Render, SharedString, TestSupportExt as _,
    Window, div, px,
};

use super::cards::muted;
use super::head;
use super::labels::usd;
use super::model::TrialView;
use super::page::TrialPage;
use super::state::{Notice, TrialState};
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::tone::Tone;
use crate::views::status::Status;
use crate::{t, tf};

/// Four cards and two diff columns read well at this width; a wider window keeps its margins.
const PAGE_W: f32 = 1240.0;

impl TrialPage {
    /// The task's state now, from the store: a pick does not always finish the task.
    pub(super) fn task_status(&self, cx: &App) -> Option<Status> {
        let d = self.data(cx);
        let n = d.node(self.state.task.as_deref()?)?;
        Some(Status::of(d, n))
    }

    /// ‹ 第 2/3 次 ›, only when the task was evaluated more than once.
    fn stepper(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.state;
        let id = &s.current()?.id;
        let at = s.list.iter().position(|t| t.id == *id)?;
        let len = s.list.len();
        (len > 1).then(|| {
            h_flex()
                .gap_1()
                .child(
                    parts::secondary("trial-prev", "‹", cx)
                        .disabled(at == 0)
                        .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.step(false)))),
                )
                .child(muted(tf!("第 {}/{} 次", "Eval {}/{}", at + 1, len), cx))
                .child(
                    parts::secondary("trial-next", "›", cx)
                        .disabled(at + 1 >= len)
                        .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.step(true)))),
                )
                .into_any_element()
        })
    }

    fn head(&self, t: &TrialView, cx: &mut Context<Self>) -> impl IntoElement {
        let mut h = head::of(t, self.task_status(cx), self.own_cost(t, cx));
        let picked = |t: &TrialView| t.picked_variant.is_some();
        if picked(t) && !self.state.shown.as_ref().is_some_and(picked) {
            h.why = t!(
                "正在把任务换成这一份改动…",
                "The task is taking over this version…"
            )
            .into();
        }
        // The check is paid from the budget too, but no version's own cap covers it.
        let money = tf!(
            "预算 {} · 已花 {}，验收也算在内",
            "Budget {} · spent {}, checks included",
            usd(t.budget_usd),
            usd(t.spent_usd)
        );
        let actions: Vec<AnyElement> = if t.state == "running" {
            vec![self.stop_button(cx).into_any_element()]
        } else {
            vec![
                self.again_button(t, cx).into_any_element(),
                Self::choose_button(cx).into_any_element(),
            ]
        };
        h_flex()
            .flex_wrap()
            .gap_3()
            .items_center()
            .child(
                v_flex()
                    .id("trial-banner")
                    .test_support()
                    .aria_label(SharedString::from(h.title.clone()))
                    .flex_1()
                    .min_w(px(300.0))
                    .gap_1()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(h.title),
                    )
                    .child(muted(h.why, cx)),
            )
            .child(muted(money, cx))
            .children(self.stepper(cx))
            .children(actions)
    }

    fn stop_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let stopping = self.state.stopping();
        let label = if stopping {
            t!("正在停…", "Stopping…")
        } else {
            t!("停止评测", "Stop eval")
        };
        parts::secondary("trial-stop", label, cx)
            .disabled(stopping || self.state.busy.is_some())
            .on_click(cx.listener(|p, _, _, cx| p.stop(cx)))
    }

    /// None of the versions will do: the task starts the way it would have without an eval.
    fn none_row(&self, t: &TrialView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.data(cx);
        // The pick itself is an ask, so `task_status` says "needs you" just when this is of use.
        let task = d.node(self.state.task.as_deref()?)?;
        let waiting = match Status::work(d, task) {
            Status::Todo | Status::Blocked | Status::Draft => true,
            // Someone was at it before the eval; "running" is an agent that rests there now.
            Status::Idle => task.display_state != "running",
            _ => false,
        };
        (waiting && t.pickable()).then(|| {
            h_flex()
                .flex_wrap()
                .gap_3()
                .child(
                    parts::secondary(
                        "trial-none",
                        t!("都不用，正常开工", "None of these: start the task"),
                        cx,
                    )
                    .disabled(self.state.busy.is_some())
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.act(cx, TrialState::start_task);
                    })),
                )
                .child(muted(
                    t!(
                        "照平常那样开一个 agent 从头做，这几份留着可以看。",
                        "An agent does the task from the start as usual; these stay here to look at."
                    ),
                    cx,
                ))
                .into_any_element()
        })
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.state;
        if let Some(e) = &s.failed {
            return muted(tf!("读不了评测：{e}", "Cannot read the eval: {e}"), cx)
                .into_any_element();
        }
        if let Some(t) = s.on_screen() {
            return v_flex()
                .gap_4()
                .child(self.head(&t, cx))
                .when(self.custom, |d| d.child(self.choose(cx)))
                .child(self.cards(&t, cx))
                .children(self.none_row(&t, cx))
                .children(super::diffview::render(self, cx))
                .into_any_element();
        }
        if s.list.is_empty() && s.listed() {
            // An estimate on screen names its own models: not the default ones beside it.
            let estimating = s.launch.as_ref().is_some_and(|l| !l.go);
            return v_flex()
                .gap_4()
                .when(!estimating, |d| d.child(self.blank(cx)))
                .when(self.custom, |d| d.child(self.choose(cx)))
                .into_any_element();
        }
        muted(t!("读取中…", "Loading…"), cx).into_any_element()
    }

    fn notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, tone) = match self.state.notice.clone()? {
            Notice::Info(t) => (t, Tone::Muted),
            Notice::Error(t) => (t, Tone::Caution),
        };
        let line = div()
            .id("trial-notice")
            .test_support()
            .aria_label(SharedString::from(text.clone()))
            .text_sm()
            .text_color(tone.hsla(cx))
            .child(text);
        let close = cx.listener(|this, _, _, cx| {
            this.state.notice = None;
            cx.notify();
        });
        let failed = tone == Tone::Caution;
        Some(parts::closable("trial-notice", line, failed, close, cx).into_any_element())
    }
}

impl Render for TrialPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep(window, cx);
        let page = div().id("trial").p_6();
        if !self.state.leaf {
            let d = self.data(cx).clone();
            return scroll::page("trial-scroll", page.child(self.leaves(&d, cx)));
        }
        self.tick(cx);
        // A launch that starts by itself has nothing to ask, unless it was refused.
        let launch = self.state.launch.clone().filter(|l| !l.go);
        let busy = self.state.busy;
        scroll::page(
            "trial-scroll",
            page.child(
                v_flex()
                    .w_full()
                    .max_w(px(PAGE_W))
                    .mx_auto()
                    .gap_4()
                    .children(self.notice(cx))
                    .children(busy.map(|b| {
                        div()
                            .id("trial-busy")
                            .test_support()
                            .aria_label(SharedString::from(b))
                            .text_sm()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(format!("⏳ {b}"))
                    }))
                    .children(
                        launch
                            .map(|l| Self::launch_card(&l, busy.is_some(), cx).into_any_element()),
                    )
                    .child(self.body(cx)),
            ),
        )
    }
}
