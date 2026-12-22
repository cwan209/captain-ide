//! A trial's variants as cards (design A, Luke 12/21): a banner that says which one to pick and
//! why, then one card per variant with its verdict up front and cost, time, turns and changes
//! under it. Ticking 对比 on one card diffs it against its base; on two, the two against each
//! other. #0, the task's own work, sits first when there is any (baseline.rs). Only a passed
//! verdict is green; caution for the rest; never the needs-you red.

use gpui_kit::base::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, px,
};

use super::labels::{
    Look, best, cost_label, diff_label, duration, model_effort, outcome_label, summary_line, usd,
    variant_verdict_label, verifying,
};
use super::model::{TrialView, Variant};
use super::page::TrialPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Narrow enough for four cards beside a terminal-width pane; more wrap to the next row.
pub(super) const CARD_MIN_W: f32 = 220.0;
/// The action row's height with a pick button, so #0's row (no pick) lines up with the others.
pub(super) const ACTIONS_H: f32 = 44.0;
/// Wide enough for "Branch" and "Commit" in English without wrapping.
const FACT_LABEL_W: f32 = 56.0;

pub(super) fn tone(l: Look) -> Tone {
    match l {
        Look::Success => Tone::Success,
        Look::Caution => Tone::Caution,
        Look::Plain => Tone::Text,
        Look::Dim => Tone::Muted,
    }
}

pub(super) fn muted(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

pub(super) fn fact(label: &'static str, value: String, look: Look, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .text_sm()
        .child(
            div()
                .w(px(FACT_LABEL_W))
                .flex_none()
                .text_color(Tone::Muted.hsla(cx))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_color(tone(look).hsla(cx))
                .child(value),
        )
}

/// The verdict line: what the person decides on. A variant still at work says so instead.
fn verdict(v: &Variant) -> (String, Look) {
    if v.outcome == "running" || verifying(v) {
        let (o, l) = outcome_label(v);
        return (o.to_owned(), l);
    }
    let (text, look) = variant_verdict_label(v);
    match look {
        Look::Success => (format!("✓ {text}"), look),
        Look::Dim => {
            let (o, l) = outcome_label(v);
            (o.to_owned(), l)
        }
        _ => (text, look),
    }
}

/// Cost, time, turns and changes, one per line.
fn facts(v: &Variant, cost: String, cl: Look, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(fact(t!("花费", "Cost"), cost, cl, cx))
        .child(fact(
            t!("用时", "Time"),
            duration(v.duration_sec),
            Look::Plain,
            cx,
        ))
        .child(fact(
            t!("轮数", "Turns"),
            v.turns.map_or("—".into(), |x| x.to_string()),
            Look::Plain,
            cx,
        ))
        .child(fact(
            t!("改动", "Diff"),
            diff_label(v.diff.as_ref()),
            Look::Plain,
            cx,
        ))
}

/// The verifier's check count when every verified variant has the same one.
fn eval_total(t: &TrialView) -> Option<u32> {
    let mut totals = t
        .variants
        .iter()
        .filter_map(|v| v.verify.as_ref().and_then(|x| x.total));
    let first = totals.next()?;
    totals.all(|x| x == first).then_some(first)
}

impl TrialPage {
    fn banner(&self, t: &TrialView, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(p) = t.picked_variant {
            let model = t
                .variants
                .iter()
                .find(|v| v.variant == p)
                .map(model_effort)
                .unwrap_or_default();
            let why = t.pick_reason.clone().unwrap_or_default();
            return Some(
                h_flex()
                    .id("trial-banner")
                    .test_support()
                    .aria_label(SharedString::from(format!("★ #{p} {model} {why}")))
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(Tone::Surface.hsla(cx))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf!("★ 已选 #{p} {model}", "★ Picked #{p} {model}")),
                    )
                    .when(!why.is_empty(), |d| {
                        d.child(muted(tf!("：{why}", ": {why}"), cx))
                    })
                    .into_any_element(),
            );
        }
        if t.state == "running" {
            return None;
        }
        if t.baseline.is_some() {
            return Some(
                muted(
                    t!(
                        "这个任务已有自己的改动，所以这次评测只用来比较，不能选。想用某个变体的改动，就新建一个任务，让它合并那个变体的分支。",
                        "This task has its own work, so this eval only compares: nothing can be picked. To use a variant's changes, start a new task and have it merge that variant's branch."
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        let n = best(t)?;
        let v = t.variants.iter().find(|v| v.variant == n)?;
        let model = model_effort(v);
        Some(
            h_flex()
                .id("trial-banner")
                .test_support()
                .aria_label(SharedString::from(format!("☆ #{n} {model}")))
                .gap_3()
                .p_3()
                .items_center()
                .rounded_lg()
                .bg(Tone::Surface.hsla(cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("☆ 建议选 #{n} {model}", "☆ Suggested: #{n} {model}")),
                        )
                        .child(muted(
                            t!(
                                "验收全过的里面最便宜。",
                                "The cheapest of those that passed acceptance."
                            ),
                            cx,
                        )),
                )
                .child(
                    parts::primary("banner-pick", tf!("选 #{n}", "Pick #{n}"))
                        .disabled(self.state.busy.is_some())
                        .on_click(cx.listener(move |p, _, w, cx| p.start_pick(n, w, cx))),
                )
                .into_any_element(),
        )
    }

    fn card(&self, t: &TrialView, v: &Variant, cx: &mut Context<Self>) -> impl IntoElement {
        let n = v.variant;
        let picked = t.picked_variant == Some(n);
        let suggested = t.pickable() && best(t) == Some(n);
        let ticked = self.state.compared().contains(&n);
        let (verdict, vl) = verdict(v);
        let (cost, cl) = cost_label(v);
        let reason = v
            .verify
            .as_ref()
            .and_then(|x| x.summary.as_deref())
            .and_then(summary_line);
        let tag = if picked {
            t!("★ 已选", "★ Picked")
        } else if suggested {
            t!("☆ 建议", "☆ Suggested")
        } else {
            ""
        };
        let can_pick = t.pickable();
        let border = if picked || suggested {
            Tone::Text
        } else {
            Tone::Border
        };
        v_flex()
            .id(SharedString::from(format!("variant-{n}")))
            .test_support()
            .aria_label(SharedString::from(format!(
                "#{n} {} {verdict} {cost}",
                model_effort(v)
            )))
            .flex_1()
            .min_w(px(CARD_MIN_W))
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(border.hsla(cx))
            .when(ticked, |d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{n} {}", model_effort(v))),
                    )
                    .child(div().flex_1())
                    .child(muted(tag, cx)),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone(vl).hsla(cx))
                    .child(verdict),
            )
            .children(reason.map(|r| muted(r, cx).into_any_element()))
            .child(facts(v, cost, cl, cx))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_h(px(ACTIONS_H))
                    .pt_3()
                    .border_t_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(
                        Checkbox::new(SharedString::from(format!("diff-{n}")))
                            .label(t!("对比", "Compare"))
                            .checked(ticked)
                            .on_click(cx.listener(move |p, _: &bool, _, cx| {
                                p.act(cx, |s| s.compare(n));
                            })),
                    )
                    .child(div().flex_1())
                    .when(can_pick, |d| {
                        // The suggested variant's pick is the area's main action.
                        let (id, label) = (
                            SharedString::from(format!("pick-{n}")),
                            t!("选这个", "Pick this"),
                        );
                        let b = if suggested {
                            parts::primary(id, label)
                        } else {
                            parts::secondary(id, label, cx)
                        };
                        d.child(
                            b.compact()
                                .disabled(self.state.busy.is_some())
                                .on_click(cx.listener(move |p, _, w, cx| p.start_pick(n, w, cx))),
                        )
                    }),
            )
    }

    /// The banner, the cards and what the comparison ticks do; the stop button while it runs.
    pub(super) fn cards(&self, t: &TrialView, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = tf!(
            "预算 {} · 已花 {} · 验收：{}",
            "Budget {} · spent {} · acceptance: {}",
            usd(t.budget_usd),
            usd(t.spent_usd),
            t.verifier
        );
        let compare_hint = match self.state.compared().as_slice() {
            [] if t.baseline.is_some() => t!(
                "勾一个「对比」看它的改动；勾 #0 和一个变体，看它和原来的差别。",
                "Tick Compare on one card to see its changes; tick #0 and a variant to compare it with the original."
            ),
            [0] => t!(
                "再勾一个变体，看它和原来的差别。",
                "Tick a variant to compare it with the original."
            ),
            [] => t!(
                "勾一个「对比」看它的改动，勾两个看两份改动的差别。",
                "Tick Compare on one card to see its changes, on two to see how they differ."
            ),
            [_] => t!(
                "改动在卡片下面；再勾一个，看两份改动的差别。",
                "The changes are below the cards; tick another to see how the two differ."
            ),
            _ => t!(
                "再勾第三个会换掉先勾的那个。",
                "A third tick replaces the first one."
            ),
        };
        let base = t
            .baseline
            .as_ref()
            .map(|b| self.baseline_card(b, eval_total(t), cx).into_any_element());
        let cards: Vec<_> = base
            .into_iter()
            .chain(
                t.variants
                    .iter()
                    .map(|v| self.card(t, v, cx).into_any_element()),
            )
            .collect();
        v_flex()
            .gap_3()
            .children(self.banner(t, cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(muted(summary, cx))
                    .child(div().flex_1())
                    .child(muted(compare_hint, cx)),
            )
            .child(h_flex().flex_wrap().gap_3().items_stretch().children(cards))
            .when(t.state == "running", |d| {
                d.child(
                    h_flex().child(
                        parts::secondary(
                            "trial-stop",
                            if self.state.stop_armed() {
                                t!("再按一次确认停止", "Press again to confirm stop")
                            } else {
                                t!("停止评测", "Stop eval")
                            },
                            cx,
                        )
                        .disabled(self.state.busy.is_some())
                        .on_click(cx.listener(|p, _, _, cx| {
                            let reqs = p.state.stop();
                            p.send(reqs, cx);
                        })),
                    ),
                )
            })
    }
}
