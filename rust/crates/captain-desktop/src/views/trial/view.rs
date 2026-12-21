//! Drawing the 评测 tab: header with the trial switcher and Eval, the launch card, the variants
//! side by side, the pick box and the diff. Only a passed verdict is green; partial, failed and
//! over-cap read as caution; nothing here is the needs-you red.

use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, IntoElement, Render, SharedString, TestSupportExt as _, Window, div,
    px,
};

use super::labels::state_label;
use super::launch::Spec;
use super::page::TrialPage;
use super::state::{Launch, Notice};
use crate::ui::tone::Tone;
use crate::{t, tf};

fn muted(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

impl TrialPage {
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        let at = s
            .current()
            .and_then(|c| s.list.iter().position(|t| t.id == c.id));
        let which = match (at, s.current()) {
            (Some(i), Some(c)) => tf!(
                "第 {}/{} 次 · {}",
                "Try {}/{} · {}",
                i + 1,
                s.list.len(),
                state_label(&c.state)
            ),
            _ => String::new(),
        };
        let spend = s.presets.as_ref().and_then(|p| {
            Some(tf!(
                "24 小时内评测花了 {}，还剩 {}",
                "Evals spent {} in 24 hours, {} left",
                super::labels::usd(p.spent_today_usd?),
                super::labels::usd(p.remaining_usd?)
            ))
        });
        // Wraps rather than pushing the Eval buttons past a narrow window's edge.
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_lg()
                    .child(tf!("评测 · {}", "Eval · {}", self.title)),
            )
            .child(
                Button::new("trial-prev")
                    .label("‹")
                    .ghost()
                    .disabled(at.is_none_or(|i| i == 0))
                    .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.step(false)))),
            )
            .child(muted(which, cx))
            .child(
                Button::new("trial-next")
                    .label("›")
                    .ghost()
                    .disabled(at.is_none_or(|i| i + 1 >= s.list.len()))
                    .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.step(true)))),
            )
            .child(div().flex_1())
            .children(spend.map(|t| muted(t, cx)))
            .child(
                Button::new("trial-eval")
                    .label(t!("🧪 用默认预设跑", "🧪 Run with the default preset"))
                    .disabled(!s.leaf)
                    .on_click(cx.listener(|p, _, _, cx| p.act(cx, |s| s.eval(None)))),
            )
            .child(
                Button::new("trial-custom")
                    .label(t!("自定义变体…", "Custom variants…"))
                    .ghost()
                    .disabled(!s.leaf)
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.custom = !p.custom;
                        cx.notify();
                    })),
            )
    }

    fn presets_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.state.presets.as_ref()?;
        let names = p.ordered();
        if names.len() < 2 || !self.state.leaf {
            return None;
        }
        Some(
            h_flex()
                .gap_1()
                .child(muted(t!("预设：", "Presets: "), cx))
                .children(names.into_iter().map(|n| {
                    let preset = p.presets.get(&n);
                    let tip = preset.map_or(String::new(), |x| {
                        tf!(
                            "{} · 预算 {}",
                            "{} · budget {}",
                            x.variants.join(", "),
                            x.budget_usd.map_or("—".into(), super::labels::usd)
                        )
                    });
                    let name = n.clone();
                    Button::new(SharedString::from(format!("preset-{n}")))
                        .label(n)
                        .ghost()
                        .tooltip(tip)
                        .on_click(cx.listener(move |p, _, _, cx| {
                            let name = name.clone();
                            p.act(cx, |s| s.eval(Some(name)));
                        }))
                }))
                .into_any_element(),
        )
    }

    fn custom_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .child(div().w(px(320.0)).child(Input::new(&self.variants)))
            .child(div().w(px(140.0)).child(Input::new(&self.budget)))
            .child(
                Button::new("custom-estimate")
                    .label(t!("估算", "Estimate"))
                    .primary()
                    .on_click(cx.listener(|p, _, _, cx| p.submit_custom(cx))),
            )
    }

    fn launch_card(l: &Launch, busy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let what = match &l.spec {
            Spec::Preset(n) => tf!("预设「{n}」", "Preset “{n}”"),
            Spec::Custom {
                variants, budget, ..
            } => tf!(
                "{}，预算 {}",
                "{}, budget {}",
                variants.join(", "),
                super::labels::usd(*budget)
            ),
        };
        let est = l.estimate.as_ref().map_or_else(
            || t!("估算中…", "Estimating…").to_owned(),
            |e| match e.total_usd {
                Some(t) if e.samples == 0 => tf!(
                    "预估至少 ~{}（还没有历史，按各模型的底价估）",
                    "Estimate at least ~{} (no history yet, priced at each model's floor)",
                    super::labels::usd(t)
                ),
                Some(t) => tf!(
                    "预估 ~{}（参考 {} 次历史）",
                    "Estimate ~{} (based on {} past runs)",
                    super::labels::usd(t),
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
        v_flex()
            .id("trial-launch")
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(Tone::Surface.hsla(cx))
            .child(div().child(tf!("开始评测：{what}", "Start eval: {what}")))
            .child(muted(est, cx))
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
                        Button::new("trial-start")
                            .label(t!("开始", "Start"))
                            .primary()
                            .disabled(!ready || busy)
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.act(cx, super::state::TrialState::confirm_launch);
                            })),
                    )
                    .child(
                        Button::new("trial-cancel")
                            .label(t!("取消", "Cancel"))
                            .ghost()
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.state.cancel_launch();
                                cx.notify();
                            })),
                    ),
            )
    }

    fn pick_box(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.picking?;
        Some(
            h_flex()
                .gap_2()
                .child(div().child(tf!("选 #{n}，理由：", "Pick #{n}, reason:")))
                .child(div().w(px(360.0)).child(Input::new(&self.reason)))
                .child(
                    Button::new("pick-confirm")
                        .label(t!("确定选它", "Pick it"))
                        .primary()
                        .disabled(self.state.busy.is_some())
                        .on_click(cx.listener(|p, _, w, cx| p.confirm_pick(w, cx))),
                )
                .child(
                    Button::new("pick-cancel")
                        .label(t!("取消", "Cancel"))
                        .ghost()
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.picking = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

impl Render for TrialPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        let body: AnyElement = if let Some(e) = &s.failed {
            muted(tf!("读不了评测：{e}", "Cannot read the eval: {e}"), cx).into_any_element()
        } else if !s.leaf {
            muted(
                t!(
                    "只能对叶子任务跑评测：在树里选一个没有子任务的任务。",
                    "Evals only run on leaf tasks: pick a task without subtasks in the tree."
                ),
                cx,
            )
            .into_any_element()
        } else if let Some(t) = s.shown.clone() {
            self.cards(&t, cx).into_any_element()
        } else if s.list.is_empty() && s.busy.is_some() {
            div().into_any_element()
        } else if s.list.is_empty() && s.task.is_some() {
            muted(
                t!("这个任务还没跑过评测。同一个任务交给几个模型 / effort 各跑一遍，按同一套验收比较，再选一个。", "This task has no evals yet. Run the same task with several models / efforts, compare them against the same acceptance, then pick one."),
                cx,
            )
            .into_any_element()
        } else {
            muted(t!("读取中…", "Loading…"), cx).into_any_element()
        };
        let notice = s.notice.clone().map(|n| {
            let (text, t) = match n {
                Notice::Info(t) => (t, Tone::Muted),
                Notice::Error(t) => (t, Tone::Caution),
            };
            div()
                .id("trial-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_sm()
                .text_color(t.hsla(cx))
                .child(text)
        });
        let launch = s.launch.clone();
        let busy = s.busy;
        v_flex()
            .id("trial")
            .size_full()
            .p_4()
            .gap_3()
            .overflow_y_scroll()
            .child(self.header(cx))
            .children(self.presets_row(cx))
            .when(self.custom, |d| d.child(self.custom_form(cx)))
            .children(launch.map(|l| Self::launch_card(&l, busy.is_some(), cx).into_any_element()))
            .children(busy.map(|b| {
                div()
                    .id("trial-busy")
                    .test_support()
                    .aria_label(SharedString::from(b))
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(format!("⏳ {b}"))
            }))
            .children(notice)
            .child(body)
            .children(self.pick_box(cx))
            .children(super::diffview::render(self, cx))
    }
}
