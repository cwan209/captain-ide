//! The red "计划等你批准" bar across the top of the plan tab (TUI review card, #138): the only red
//! on the page, because it is the one thing waiting on the person.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div};

use super::comments::Draft;
use super::model::bar;
use super::page::PlanPage;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

/// The page's approve key (`PlanPage::key`), shown on the approve button.
const APPROVE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

impl PlanPage {
    pub(super) fn bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = bar(&self.data)?;
        let red = Tone::NeedsYou.hsla(cx);
        let approve = b.approve.clone();
        let ask = b.ask_id.clone();
        let mut lines = b.lines.iter();
        let head = lines.next().cloned().unwrap_or_default();
        Some(
            h_flex()
                .id("plan-bar")
                .test_support()
                .aria_label(SharedString::from(b.lines.join("\n")))
                .w_full()
                .px_5()
                .py_3()
                .gap_4()
                .bg(red.opacity(0.08))
                .border_b_1()
                .border_color(red)
                .child(
                    v_flex()
                        .flex_1()
                        // Long lines wrap here; the buttons keep their size and stay on screen.
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_color(red)
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(head),
                        )
                        .children(lines.map(|l| div().text_sm().child(l.clone())))
                        .children(
                            matches!(self.drafting, Draft::SendBack(_)).then(|| self.composer(cx)),
                        ),
                )
                .child(parts::with_keys(
                    "plan-approve-keys",
                    parts::primary("plan-approve", t!("批准并开始", "Approve and start"))
                        .on_click(cx.listener(move |p, _, _, cx| p.run(approve.clone(), cx))),
                    t!(
                        "批准这份计划，开始跑",
                        "Approve this plan and start the run"
                    ),
                    parts::key(APPROVE_KEY),
                ))
                .children(b.can_send_back.then(|| {
                    parts::secondary("plan-send-back", t!("要求修改", "Request changes"), cx)
                        .flex_none()
                        .on_click(cx.listener(move |p, _, window, cx| {
                            p.start(Draft::SendBack(ask.clone()), window, cx);
                        }))
                }))
                .into_any_element(),
        )
    }
}
