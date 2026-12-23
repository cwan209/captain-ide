//! The versions side by side (design A, Luke 12/21; the race, 12/22): what each is doing or how
//! its check went, the done-when, its cost and time against the others', and its two actions.
//! Ticking 对比 opens the comparison under the cards (diffview.rs). #0, the task's own work, sits
//! first when there is any (baseline.rs). Only a passed verdict is green; caution for the rest.

use gpui_kit::base::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, px,
};

use super::head;
use super::labels::{
    Look, best, cost_label, diff_label, duration, model_effort, outcome_label, own_is_best,
    report_lines, variant_verdict_label,
};
use super::model::{TrialView, Variant};
use super::page::TrialPage;
use super::race::{Lane, Stage, clock, criteria, lanes, own_cost};
use crate::app::nav;
use crate::app::routes::Route;
use crate::ui::parts;
use crate::ui::progress::{Segment, meter, segments};
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Narrow enough for four cards beside a terminal-width pane; more wrap to the next row.
pub(super) const CARD_MIN_W: f32 = 220.0;
/// The action row's height with a pick button, so #0's row (no pick) lines up with the others.
const ACTIONS_H: f32 = 44.0;
/// More done-when lines than this push the figures off the screen.
const CRITERIA_MOST: usize = 4;
/// Of a check that did not pass, how much of its report a card shows.
const REPORT_LINES: usize = 3;
/// The versions not picked step back.
const LEFT_OUT: f32 = 0.55;

pub(super) fn muted(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

/// Everything a card draws, for a variant and for #0 alike.
pub(super) struct Card {
    pub no: u32,
    pub name: String,
    pub tag: &'static str,
    pub ring: Ring,
    pub word: String,
    pub look: Look,
    pub diff: String,
    pub criteria: Vec<String>,
    pub report: Vec<String>,
    pub meters: Vec<Meter>,
    /// The three stages, while the race is on.
    pub stages: Option<[Segment; 3]>,
    /// Its changes can be read.
    pub comparable: bool,
}

pub(super) struct Meter {
    pub label: &'static str,
    pub value: String,
    pub look: Look,
    pub filled: f32,
}

fn tone(l: Look) -> Tone {
    match l {
        Look::Success => Tone::Success,
        Look::Caution => Tone::Caution,
        Look::Plain => Tone::Text,
        Look::Dim => Tone::Muted,
    }
}

fn ring(s: Stage) -> Ring {
    match s {
        Stage::Waiting => Ring::Todo,
        Stage::Working => Ring::Running,
        Stage::Asking => Ring::NeedsYou,
        Stage::Checking => Ring::Verifying,
        Stage::Passed => Ring::Done,
        Stage::Short => Ring::Failed,
        Stage::Stopped => Ring::Stopped,
    }
}

/// What a version is doing, or the verdict the person decides on.
fn word(v: &Variant, s: Stage) -> (String, Look) {
    match s {
        Stage::Waiting => (t!("准备中", "Getting ready").into(), Look::Dim),
        Stage::Working => match v.turns.filter(|n| *n > 0) {
            Some(n) => (tf!("在做，第 {n} 轮", "At work, turn {n}"), Look::Plain),
            None => (t!("在做", "At work").into(), Look::Plain),
        },
        Stage::Asking => (
            t!("在等你回答", "Waits for your answer").into(),
            Look::Plain,
        ),
        Stage::Checking => (t!("验收中", "Being checked").into(), Look::Plain),
        Stage::Passed | Stage::Short | Stage::Stopped => {
            let (text, look) = variant_verdict_label(v);
            if look == Look::Dim {
                let (o, l) = outcome_label(v);
                (o.to_owned(), l)
            } else {
                (text, look)
            }
        }
    }
}

/// At work, checked, result: a stage reached is filled, never a guess at how far along it is.
fn stages(s: Stage) -> [Segment; 3] {
    let (tone, reached) = match s {
        Stage::Waiting => (Tone::Running, 0),
        Stage::Working | Stage::Asking => (Tone::Running, 1),
        Stage::Checking => (Tone::Running, 2),
        Stage::Passed => (Tone::Success, 3),
        Stage::Short => (Tone::Caution, 3),
        Stage::Stopped => (Tone::Muted, 3),
    };
    [0, 1, 2].map(|i| Segment::new(tone, if i < reached { 1.0 } else { 0.0 }))
}

/// Four cards in a row leave no room for both: the model's name matters more, and the headline
/// says which one the star is about.
fn narrow(t: &TrialView) -> bool {
    t.variants.len() + usize::from(t.baseline.is_some()) > 3
}

fn best_tag(t: &TrialView) -> &'static str {
    if narrow(t) {
        "☆"
    } else {
        t!("☆ 最划算", "☆ Best value")
    }
}

impl Card {
    fn of(t: &TrialView, v: &Variant, lane: Lane, own: Option<f64>, acceptance: &str) -> Self {
        let (word, look) = word(v, lane.stage);
        let (cost, cost_look) = match v.cost_usd {
            // Claude says what a turn cost when it ends, not on the way.
            None if lane.stage.live() => {
                (t!("做完才知道", "Known when done").to_owned(), Look::Dim)
            }
            _ => cost_label(v),
        };
        let passed = lane.stage == Stage::Passed;
        let total = v.verify.as_ref().and_then(|x| x.total);
        // Short of the done-when, the counts do not say which line failed: the report does.
        let criteria = if passed || lane.stage.live() {
            criteria(acceptance, total)
        } else {
            Vec::new()
        };
        let report = v
            .verify
            .as_ref()
            .filter(|_| !passed)
            .and_then(|x| x.summary.as_deref())
            .map(|s| report_lines(&super::said::in_our_words(s), REPORT_LINES))
            .unwrap_or_default();
        let time = match lane.seconds {
            Some(s) if lane.stage.live() => clock(s),
            s => duration(s),
        };
        #[allow(clippy::cast_precision_loss)]
        let time = match lane.waited {
            w if w > 0 => {
                let wait = duration(Some(w as f64));
                tf!("{time}，另等你 {wait}", "{time} + {wait} waiting for you")
            }
            _ => time,
        };
        let tag = if t.picked_variant == Some(v.variant) {
            if narrow(t) {
                "★"
            } else {
                t!("★ 已选", "★ Picked")
            }
        } else if t.state != "running"
            && t.picked_variant.is_none()
            && best(t) == Some(v.variant)
            && !own_is_best(t, own)
        {
            best_tag(t)
        } else {
            ""
        };
        Self {
            no: v.variant,
            name: format!("#{} {}", v.variant, model_effort(v)),
            tag,
            ring: ring(lane.stage),
            word,
            look,
            diff: v
                .diff
                .as_ref()
                .map_or_else(String::new, |d| diff_label(Some(d))),
            criteria,
            report,
            meters: vec![
                Meter {
                    label: t!("花费", "Cost"),
                    value: cost,
                    look: cost_look,
                    filled: lane.cost,
                },
                Meter {
                    label: t!("用时", "Time"),
                    value: time,
                    look: Look::Plain,
                    filled: lane.time,
                },
            ],
            stages: (t.state == "running").then(|| stages(lane.stage)),
            comparable: !lane.stage.live(),
        }
    }
}

fn criteria_rows(c: &Card, cx: &App) -> Vec<AnyElement> {
    let done = c.ring == Ring::Done;
    let shown = c.criteria.iter().take(CRITERIA_MOST).enumerate();
    let mut rows: Vec<_> = shown
        .map(|(i, line)| {
            let ring = if done { Ring::Done } else { Ring::Todo };
            let id = SharedString::from(format!("criterion-{}-{i}", c.no));
            h_flex()
                .gap_2()
                .items_start()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .pt(px(3.0))
                        .child(StatusRing::new(id, ring).size(px(12.0))),
                )
                .child(div().flex_1().min_w_0().line_clamp(2).child(line.clone()))
                .into_any_element()
        })
        .collect();
    let more = c.criteria.len().saturating_sub(CRITERIA_MOST);
    if more > 0 {
        rows.push(muted(tf!("还有 {more} 条", "{more} more"), cx).into_any_element());
    }
    rows
}

fn meter_row(no: u32, m: &Meter, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .text_sm()
                .child(
                    div()
                        .flex_1()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(m.label),
                )
                .child(
                    div()
                        .text_color(tone(m.look).hsla(cx))
                        .child(m.value.clone()),
                ),
        )
        .child(meter(
            SharedString::from(format!("meter-{no}-{}", m.label)),
            Tone::Muted,
            m.filled,
        ))
}

impl TrialPage {
    fn pick_button(&self, n: u32, best: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = SharedString::from(format!("pick-{n}"));
        let label = t!("选这个", "Pick this");
        // The suggested version's pick is the page's main action.
        let b = if best {
            parts::primary(id, label)
        } else {
            parts::secondary(id, label, cx)
        };
        b.compact()
            .disabled(self.state.busy.is_some())
            .on_click(cx.listener(move |p, _, _, cx| p.pick(n, cx)))
    }

    /// One version, drawn. `extra` is its own button at the right of the last row.
    pub(super) fn card(
        &self,
        c: &Card,
        extra: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let n = c.no;
        let ticked = self.state.compare.ticks().contains(&n);
        let figures: Vec<_> = c
            .meters
            .iter()
            .map(|m| format!("{} {}", m.label, m.value))
            .collect();
        let said = format!("{} {} {}", c.name, c.word, figures.join(" "));
        let border = if n == 0 {
            // The plain border is too faint for the dashes to read as dashes.
            Tone::Muted
        } else if ticked || !c.tag.is_empty() {
            Tone::Text
        } else {
            Tone::Border
        };
        v_flex()
            .id(SharedString::from(format!("variant-{n}")))
            .test_support()
            .aria_label(SharedString::from(said))
            .flex_1()
            .min_w(px(CARD_MIN_W))
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .when(n == 0, Styled::border_dashed)
            .border_color(border.hsla(cx))
            .when(n > 0, |d| d.bg(Tone::Surface.hsla(cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.name.clone()),
                    )
                    .child(div().flex_none().text_sm().child(c.tag)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(StatusRing::new(
                        SharedString::from(format!("ring-{n}")),
                        c.ring,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_color(tone(c.look).hsla(cx))
                            .child(c.word.clone()),
                    )
                    .child(muted(c.diff.clone(), cx)),
            )
            .children(
                c.stages
                    .map(|s| segments(SharedString::from(format!("stages-{n}")), s, px(4.0))),
            )
            .children(criteria_rows(c, cx))
            .children(
                c.report
                    .iter()
                    .map(|r| muted(r.clone(), cx).into_any_element()),
            )
            .child(div().flex_1())
            .children(
                c.meters
                    .iter()
                    .map(|m| meter_row(n, m, cx).into_any_element()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_h(px(ACTIONS_H))
                    .when(c.comparable, |d| {
                        d.child(
                            Checkbox::new(SharedString::from(format!("diff-{n}")))
                                .label(t!("对比", "Compare"))
                                .checked(ticked)
                                .on_click(cx.listener(move |p, _: &bool, _, cx| {
                                    p.act(cx, |s| s.compare(n));
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .children(extra),
            )
    }

    fn variant_card(
        &self,
        t: &TrialView,
        v: &Variant,
        lane: Lane,
        acceptance: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = v.variant;
        let mut card = Card::of(t, v, lane, self.own_cost(t, cx), acceptance);
        let at_work = head::at_work(self.task_status(cx));
        if at_work && t.picked_variant.is_none() {
            card.tag = "";
        }
        let extra = if lane.stage == Stage::Asking {
            let b = parts::primary(
                SharedString::from(format!("answer-{n}")),
                t!("去回答", "Answer it"),
            );
            let ask = self
                .data(cx)
                .asks()
                .find(|a| a.run_id.is_some() && a.run_id == v.run)
                .map(|a| a.id.clone());
            Some(
                b.compact()
                    .on_click(move |_, _, cx| match &ask {
                        Some(id) => crate::views::asks::held::show(id, cx),
                        None => nav::go(Route::NeedsYou, cx),
                    })
                    .into_any_element(),
            )
        } else {
            (t.can_pick(v) && !at_work).then(|| {
                self.pick_button(n, best(t) == Some(n), cx)
                    .into_any_element()
            })
        };
        let left_out = t.picked_variant.is_some_and(|p| p != n);
        div()
            .flex()
            .flex_1()
            .min_w(px(CARD_MIN_W))
            .when(left_out, |d| d.opacity(LEFT_OUT))
            .child(self.card(&card, extra, cx))
            .into_any_element()
    }

    /// What #0 cost.
    pub(super) fn own_cost(&self, t: &TrialView, cx: &App) -> Option<f64> {
        t.baseline.as_ref()?;
        let picked = self.node(cx).and_then(|n| n.picked_run_id.as_deref());
        own_cost(&self.state.runs, picked)
    }

    /// The cards and what the comparison ticks do.
    pub(super) fn cards(&self, t: &TrialView, cx: &mut Context<Self>) -> impl IntoElement {
        let compare_hint = match self.state.compare.ticks() {
            [] => t!(
                "勾「对比」，看改动有什么不一样。",
                "Tick Compare to see how the changes differ."
            ),
            [_] => t!(
                "再勾一个，并排看两份改动。",
                "Tick another to see both side by side."
            ),
            _ => t!(
                "再勾第三个，会换掉先勾的那个。",
                "A third tick replaces the first one."
            ),
        };
        let own_cost = self.own_cost(t, cx);
        let asking: Vec<String> = self
            .data(cx)
            .asks()
            .filter_map(|a| a.run_id.clone())
            .collect();
        let acceptance = self.node(cx).map(|n| n.acceptance.clone());
        let acceptance = acceptance.unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0);
        let lanes = lanes(
            t,
            &self.state.runs,
            &asking,
            &self.state.waits,
            own_cost,
            now,
        );
        let mut cards = Vec::new();
        if let Some(b) = &t.baseline {
            let mut own = super::baseline::card(t, b, own_cost, &acceptance);
            if own_is_best(t, own_cost) {
                own.tag = best_tag(t);
            }
            cards.push(self.card(&own, None, cx).into_any_element());
        }
        for (v, lane) in t.variants.iter().zip(lanes) {
            cards.push(self.variant_card(t, v, lane, &acceptance, cx));
        }
        let live = t.state == "running";
        v_flex()
            .gap_3()
            .child(h_flex().flex_wrap().gap_3().items_stretch().children(cards))
            .when(!live, |d| d.child(muted(compare_hint, cx)))
    }
}
