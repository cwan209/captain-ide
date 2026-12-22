//! #0 on the eval tab: the task's own work as a dashed card beside the variants (Luke 12/21:
//! evals mostly run on finished tasks, so what shipped is the yardstick). It has no cost or
//! pick; its 对比 tick with one variant's diffs that variant against this work.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, px};

use super::cards::{ACTIONS_H, CARD_MIN_W, fact, muted, tone};
use super::labels::{Look, diff_label, verdict_label, whose_check};
use super::model::{Baseline, Verify};
use super::page::TrialPage;
use crate::t;
use crate::ui::tone::Tone;

/// The task's last verdict, labelled like a variant's; "not checked" when it never had one.
fn verdict(b: &Baseline) -> (String, Look) {
    let Some(v) = &b.verdict else {
        return (t!("没验收过", "Not checked").into(), Look::Dim);
    };
    let (text, look) = verdict_label(Some(&Verify {
        verdict: Some(v.verdict.clone()),
        passed: v.passed,
        total: v.total,
        ..Verify::default()
    }));
    if look == Look::Success {
        (format!("✓ {text}"), look)
    } else {
        (text, look)
    }
}

impl TrialPage {
    /// `eval_total`: how many checks this eval's verifier counted, when the variants agree on it.
    pub(super) fn baseline_card(
        &self,
        b: &Baseline,
        eval_total: Option<u32>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ticked = self.state.compare.ticks().contains(&0);
        let (verdict, vl) = verdict(b);
        let whose = whose_check(b, eval_total);
        let sha: String = b.sha.chars().take(7).collect();
        v_flex()
            .id("variant-0")
            .test_support()
            .aria_label(SharedString::from(format!(
                "#0 {} {verdict}",
                t!("原来的", "original")
            )))
            .flex_1()
            .min_w(px(CARD_MIN_W))
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_dashed()
            // The plain border is too faint for the dashes to read as dashes.
            .border_color(Tone::Muted.hsla(cx))
            .when(ticked, |d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("#0 原来的", "#0 original")),
                    )
                    .child(div().flex_1())
                    .child(muted(t!("任务自己的改动", "The task's own work"), cx)),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone(vl).hsla(cx))
                    .child(verdict),
            )
            .child(muted(whose, cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(fact(
                        t!("分支", "Branch"),
                        b.branch.clone(),
                        Look::Plain,
                        cx,
                    ))
                    .child(fact(t!("提交", "Commit"), sha, Look::Plain, cx))
                    .child(fact(
                        t!("改动", "Diff"),
                        diff_label(Some(&b.diff)),
                        Look::Plain,
                        cx,
                    )),
            )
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
                        Checkbox::new("diff-0")
                            .label(t!("对比", "Compare"))
                            .checked(ticked)
                            .on_click(cx.listener(|p, _: &bool, _, cx| {
                                p.act(cx, |s| s.compare(0));
                            })),
                    ),
            )
    }
}
