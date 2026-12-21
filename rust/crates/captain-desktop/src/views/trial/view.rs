//! Drawing the 试验 tab: header with the trial switcher and Eval, the launch card, the variants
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

use super::labels::{
    Look, best, cost_label, diff_label, duration, model_effort, outcome_label, state_label,
    variant_verdict_label,
};
use super::launch::Spec;
use super::model::{TrialView, Variant};
use super::page::TrialPage;
use super::state::{Launch, Notice};
use crate::ui::tone::Tone;
use crate::{t, tf};

// Narrow enough that the row's buttons fit beside a terminal-width pane; when they don't, the
// row wraps them under the numbers instead of clipping them.
const MODEL_W: f32 = 120.0;
const COST_W: f32 = 130.0;
const DIFF_W: f32 = 120.0;

fn tone(l: Look) -> Tone {
    match l {
        Look::Success => Tone::Success,
        Look::Caution => Tone::Caution,
        Look::Plain => Tone::Text,
        Look::Dim => Tone::Muted,
    }
}

fn cell(text: impl Into<SharedString>, look: Look, w: f32, cx: &App) -> impl IntoElement {
    div()
        .w(px(w))
        .flex_none()
        .truncate()
        .text_sm()
        .text_color(tone(look).hsla(cx))
        .child(text.into())
}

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
                "24 小时内试验花了 {}，还剩 {}",
                "Trials spent {} in 24 hours, {} left",
                super::labels::usd(p.spent_today_usd?),
                super::labels::usd(p.remaining_usd?)
            ))
        });
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_lg()
                    .child(tf!("试验 · {}", "Trial · {}", self.title)),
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
            .child(div().child(tf!("开始试验：{what}", "Start trial: {what}")))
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

    fn variant_row(&self, t: &TrialView, v: &Variant, cx: &mut Context<Self>) -> impl IntoElement {
        let n = v.variant;
        let picked = t.picked_variant == Some(n);
        let suggested = t.picked_variant.is_none() && best(t) == Some(n);
        let (outcome, ol) = outcome_label(v);
        let (verdict, vl) = variant_verdict_label(v);
        let (cost, cl) = cost_label(v);
        let marked = self.state.marked == Some(n);
        let mark = if picked {
            "★"
        } else if suggested {
            "☆"
        } else {
            ""
        };
        h_flex()
            .id(SharedString::from(format!("variant-{n}")))
            .test_support()
            .aria_label(SharedString::from(format!(
                "#{n} {} {outcome} {verdict} {cost}",
                model_effort(v)
            )))
            .flex_wrap()
            .gap_x_2()
            .py_1()
            .items_center()
            .when(marked, |d| d.bg(Tone::Selected.hsla(cx)))
            .child(cell(format!("{mark}#{n}"), Look::Plain, 44.0, cx))
            .child(cell(model_effort(v), Look::Plain, MODEL_W, cx))
            .child(cell(outcome, ol, 96.0, cx))
            .child(cell(verdict, vl, 96.0, cx))
            .child(cell(cost, cl, COST_W, cx))
            .child(cell(duration(v.duration_sec), Look::Dim, 56.0, cx))
            .child(cell(
                v.turns.map_or("—".into(), |x| tf!("{x} 轮", "{x} turns")),
                Look::Dim,
                56.0,
                cx,
            ))
            .child(cell(diff_label(v.diff.as_ref()), Look::Dim, DIFF_W, cx))
            .child(
                Button::new(SharedString::from(format!("diff-{n}")))
                    .label(t!("看改动", "View changes"))
                    .ghost()
                    .compact()
                    .on_click(cx.listener(move |p, _, _, cx| p.act(cx, |s| s.diff_base(n)))),
            )
            .child(
                Button::new(SharedString::from(format!("mark-{n}")))
                    .label(match self.state.marked {
                        Some(m) if m == n => t!("取消对比", "Cancel compare").to_owned(),
                        Some(m) => tf!("和 #{m} 比", "Compare with #{m}"),
                        None => t!("对比…", "Compare…").to_owned(),
                    })
                    .ghost()
                    .compact()
                    .on_click(cx.listener(move |p, _, _, cx| p.act(cx, |s| s.mark(n)))),
            )
            .when(t.picked_variant.is_none() && t.state != "running", |row| {
                row.child(
                    Button::new(SharedString::from(format!("pick-{n}")))
                        .label(t!("选这个", "Pick this"))
                        .compact()
                        .disabled(self.state.busy.is_some())
                        .on_click(cx.listener(move |p, _, w, cx| p.start_pick(n, w, cx))),
                )
            })
    }

    fn table(&self, t: &TrialView, cx: &mut Context<Self>) -> impl IntoElement {
        let head = h_flex()
            .gap_2()
            .child(cell("", Look::Dim, 44.0, cx))
            .child(cell(t!("模型", "Model"), Look::Dim, MODEL_W, cx))
            .child(cell(t!("结果", "Result"), Look::Dim, 96.0, cx))
            .child(cell(t!("验收", "Verifier"), Look::Dim, 96.0, cx))
            .child(cell(t!("花费", "Cost"), Look::Dim, COST_W, cx))
            .child(cell(t!("时间", "Time"), Look::Dim, 56.0, cx))
            .child(cell(t!("轮数", "Turns"), Look::Dim, 56.0, cx))
            .child(cell(t!("改动", "Changes"), Look::Dim, DIFF_W, cx));
        let rows: Vec<_> = t
            .variants
            .iter()
            .map(|v| self.variant_row(t, v, cx).into_any_element())
            .collect();
        let summary = tf!(
            "预算 {} · 已花 {} · 验收：{}",
            "Budget {} · spent {} · acceptance: {}",
            super::labels::usd(t.budget_usd),
            super::labels::usd(t.spent_usd),
            t.verifier
        );
        v_flex()
            .gap_1()
            .child(muted(summary, cx))
            .children(t.picked_variant.map(|p| {
                muted(
                    tf!(
                        "已选 #{p}：{}",
                        "Picked #{p}: {}",
                        t.pick_reason.clone().unwrap_or_default()
                    ),
                    cx,
                )
            }))
            .children(self.state.marked.map(|m| {
                muted(
                    tf!(
                        "已选 #{m}：再点另一行的「和 #{m} 比」看两份改动的差别，点「取消对比」退出。",
                        "#{m} chosen: press Compare with #{m} on another row to see how the two differ, or Cancel compare."
                    ),
                    cx,
                )
            }))
            .child(head)
            .children(rows)
            .when(t.state == "running", |d| {
                d.child(
                    h_flex().child(
                        Button::new("trial-stop")
                            .label(if self.state.stop_armed() {
                                t!("再按一次确认停止", "Press again to confirm stop")
                            } else {
                                t!("停止试验", "Stop trial")
                            })
                            .ghost()
                            .disabled(self.state.busy.is_some())
                            .on_click(cx.listener(|p, _, _, cx| {
                                let reqs = p.state.stop();
                                p.send(reqs, cx);
                            })),
                    ),
                )
            })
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
            muted(tf!("读不了试验：{e}", "Cannot read the trial: {e}"), cx).into_any_element()
        } else if !s.leaf {
            muted(
                t!(
                    "只能对叶子任务跑试验：在树里选一个没有子任务的任务。",
                    "Trials only run on leaf tasks: pick a task without subtasks in the tree."
                ),
                cx,
            )
            .into_any_element()
        } else if let Some(t) = s.shown.clone() {
            self.table(&t, cx).into_any_element()
        } else if s.list.is_empty() && s.busy.is_some() {
            div().into_any_element()
        } else if s.list.is_empty() && s.task.is_some() {
            muted(
                t!("这个任务还没跑过试验。同一个任务交给几个模型 / effort 各跑一遍，按同一套验收比较，再选一个。", "This task has no trials yet. Run the same task with several models / efforts, compare them against the same acceptance, then pick one."),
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
