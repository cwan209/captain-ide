//! Starting an eval: the page of a task that has none yet, the choice of models, and the card a
//! launch waits on. A press that names its budget starts at once; models typed by hand show their
//! estimate first.

use gpui_kit::base::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, px,
};

use super::cards::muted;
use super::labels::usd;
use super::launch::Spec;
use super::model::{Preset, TrialView};
use super::page::TrialPage;
use super::state::{Launch, TrialState};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

const BLANK_W: f32 = 560.0;

fn models(names: &[String]) -> String {
    names.join(t!("、", ", "))
}

fn preset_line(p: &Preset) -> String {
    let budget = p.budget_usd.map_or("—".into(), usd);
    tf!(
        "{}，预算 {budget}",
        "{}, budget {budget}",
        models(&p.variants)
    )
}

impl TrialPage {
    /// A task without evals: what one is for, and one button.
    pub(super) fn blank(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let preset = self
            .state
            .presets
            .as_ref()
            .and_then(|p| p.presets.get(&p.default_name()?));
        let what = preset.map(|p| {
            tf!(
                "让 {} 各做一遍，同样的完成条件，做完告诉你选哪份。",
                "{} each do the whole task against the same acceptance criteria; then this page says which to pick.",
                models(&p.variants)
            )
        });
        let go = preset.map(|p| {
            let budget = p.budget_usd.map_or("—".into(), usd);
            parts::primary(
                "trial-eval",
                tf!("开始评测，预算 {budget}", "Start, budget {budget}"),
            )
            .disabled(self.state.busy.is_some() || self.state.launch.is_some())
            .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.go(None))))
        });
        v_flex().w_full().items_center().pt(px(64.0)).child(
            v_flex()
                .max_w(px(BLANK_W))
                .gap_4()
                .items_center()
                .text_center()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t!(
                    "哪个模型做这件事最划算？",
                    "Which model does this for the least?"
                )))
                .children(what.map(|w| muted(w, cx)))
                .child(h_flex().gap_2().children(go).child(Self::choose_button(cx))),
        )
    }

    /// Opens and closes the choice of models.
    pub(super) fn choose_button(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        parts::secondary("trial-custom", t!("换模型…", "Other models…"), cx).on_click(cx.listener(
            |p, _, _, cx| {
                p.custom = !p.custom;
                p.form_error = None;
                cx.notify();
            },
        ))
    }

    /// The same models and budget once more.
    pub(super) fn again_button(
        &self,
        t: &TrialView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let spec = Spec::again(t);
        let label = tf!(
            "再跑一次，预算 {}",
            "Run again, budget {}",
            usd(t.budget_usd)
        );
        parts::secondary("trial-again", label, cx)
            .disabled(self.state.busy.is_some() || self.state.launch.is_some())
            .on_click(cx.listener(move |p, _, _, cx| {
                let spec = spec.clone();
                p.act(cx, |s| s.go(Some(spec)));
            }))
    }

    /// The presets, models typed by hand, and what evals may still spend today.
    pub(super) fn choose(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let presets = self.state.presets.as_ref();
        let rows: Vec<AnyElement> = presets
            .iter()
            .flat_map(|p| p.ordered().into_iter().map(|n| (p.presets.get(&n), n)))
            .filter_map(|(p, n)| Some((preset_line(p?), n)))
            .map(|(line, n)| {
                let spec = Spec::Preset(n.clone());
                h_flex()
                    .gap_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(n.clone()))
                    .child(div().flex_1().min_w_0().child(muted(line, cx)))
                    .child(
                        parts::secondary(
                            SharedString::from(format!("preset-{n}")),
                            t!("开始", "Start"),
                            cx,
                        )
                        .on_click(cx.listener(move |p, _, _, cx| {
                            let spec = spec.clone();
                            p.custom = false;
                            p.act(cx, |s| s.go(Some(spec)));
                        })),
                    )
                    .into_any_element()
            })
            .collect();
        let spend = presets.and_then(|p| {
            Some(tf!(
                "24 小时内评测花了 {}，还剩 {}",
                "Evals spent {} in 24 hours, {} left",
                usd(p.spent_today_usd?),
                usd(p.remaining_usd?)
            ))
        });
        parts::card(cx)
            .gap_3()
            .children(rows)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .id("eval-models")
                            .test_support()
                            .flex_1()
                            .min_w(px(260.0))
                            .child(Input::new(&self.variants)),
                    )
                    .child(
                        div()
                            .id("eval-budget")
                            .test_support()
                            .w(px(160.0))
                            .child(Input::new(&self.budget)),
                    )
                    .child(
                        parts::secondary("custom-estimate", t!("估算花费", "Estimate"), cx)
                            .on_click(cx.listener(|p, _, _, cx| p.submit_custom(cx))),
                    ),
            )
            .children(self.form_error.clone().map(|e| {
                div()
                    .id("eval-form-error")
                    .test_support()
                    .aria_label(SharedString::from(e.clone()))
                    .text_sm()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(e)
            }))
            .children(spend.map(|s| muted(s, cx)))
    }

    pub(super) fn launch_card(l: &Launch, busy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let what = match &l.spec {
            Spec::Preset(n) => n.clone(),
            Spec::Custom { variants, .. } => models(variants),
        };
        let est = l.estimate.as_ref().map_or_else(
            || t!("估算中…", "Estimating…").to_owned(),
            |e| match e.total_usd {
                Some(t) if e.samples == 0 => tf!(
                    "预估至少 ~{}（还没有历史，按各模型的底价估）",
                    "Estimate at least ~{} (no history yet, priced at each model's floor)",
                    usd(t)
                ),
                Some(t) => tf!(
                    "预估 ~{}（参考 {} 次历史）",
                    "Estimate ~{} (based on {} past runs)",
                    usd(t),
                    e.samples
                ),
                None => t!(
                    "没有历史可参考，估不出花费",
                    "No history to go by, cannot estimate the cost"
                )
                .into(),
            },
        );
        let ready = l.estimate.is_some() && l.refused.is_none();
        parts::card(cx)
            .id("trial-launch")
            .gap_2()
            .child(div().child(tf!("开始评测：{what}", "Start eval: {what}")))
            // Refused before there was an estimate: nothing is being worked out any more.
            .children((l.estimate.is_some() || l.refused.is_none()).then(|| muted(est, cx)))
            .children(l.refused.clone().map(|r| {
                div()
                    .id("trial-refused")
                    .test_support()
                    .aria_label(SharedString::from(r.clone()))
                    .text_sm()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(r)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        parts::primary("trial-start", t!("开始", "Start"))
                            .disabled(!ready || busy)
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.act(cx, TrialState::confirm_launch);
                            })),
                    )
                    .child(
                        parts::secondary("trial-cancel", t!("取消", "Cancel"), cx).on_click(
                            cx.listener(|p, _, _, cx| {
                                p.state.cancel_launch();
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }
}
