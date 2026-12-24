//! The introduction of a plan, before its tasks: how it works today and after, each with its
//! drawing, then the way there (Luke 12/24: "没有介绍，没有画图"). // lang: as-is

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FontWeight, Rems, SharedString, TestSupportExt as _, div, rems,
};

use super::page::PlanPage;
use super::parts::{Opening, What};
use super::parts_view::{card, heading};
use crate::t;
use crate::ui::tone::Tone;

/// Longer lines are hard to follow back to the next one.
pub(super) const READABLE: Rems = rems(44.);

/// Whether there is more than the problem, which stands under the goal.
pub(super) fn has_more(o: &Opening) -> bool {
    o.today.is_some() || o.after.is_some() || o.approach.is_some() || !o.left_out.is_empty()
}

impl PlanPage {
    pub(super) fn opening(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let today = self.picture(
            "plan-today",
            t!("现在", "Today"),
            What::Today,
            What::TodayDrawing,
            cx,
        );
        let after = self.picture(
            "plan-after",
            t!("改完以后", "After this plan"),
            What::After,
            What::AfterDrawing,
            cx,
        );
        let approach = self.part(What::Approach, cx).map(|a| {
            v_flex()
                .gap_2()
                .child(heading(t!("怎么做", "The approach")))
                .child(div().text_sm().max_w(READABLE).child(a))
        });
        let left_out: Vec<_> = (0..)
            .map_while(|i| self.part(What::LeftOut(i), cx))
            .map(|one| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_none().text_color(muted).child("•")) // lang: as-is
                    .child(div().flex_1().min_w_0().child(one))
            })
            .collect();
        let left_out = (!left_out.is_empty()).then(|| {
            v_flex()
                .gap_2()
                .child(heading(t!("这次故意不做", "Left out on purpose")))
                .child(
                    v_flex()
                        .gap_1()
                        .text_sm()
                        .max_w(READABLE)
                        .children(left_out),
                )
        });
        v_flex()
            .id("plan-opening")
            .test_support()
            .gap_3()
            .children(today)
            .children(after)
            .children(approach)
            .children(left_out)
            .into_any_element()
    }

    /// How it works, in words with the drawing under them.
    fn picture(
        &self,
        id: &'static str,
        title: &'static str,
        text: What,
        drawing: What,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let words = self.part(text, cx)?;
        let drawing = self.part(drawing, cx);
        Some(
            card(cx)
                .id(SharedString::from(id))
                .test_support()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_sm().max_w(READABLE).child(words))
                .children(drawing.map(|d| div().w_full().pt_2().child(d)))
                .into_any_element(),
        )
    }
}
