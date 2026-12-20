//! The pane's status line: why the screen is not live (attach failed, the daemon went away and the
//! pane is reconnecting, the run ended). Without it a failed attach was just a black pane.

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px};

use super::TermPane;
use crate::ui::tone::Tone;

impl TermPane {
    /// A line along the bottom of the pane while there is something to say; neutral colours,
    /// because a lost connection or an ended run is information, not something the person owes.
    pub(super) fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text: SharedString = self.shared.borrow().status.clone()?.into();
        Some(
            div()
                .id("term-status")
                .test_support()
                .aria_label(text.clone())
                .absolute()
                .bottom(px(0.))
                .left(px(0.))
                .right(px(0.))
                .px(px(8.))
                .py(px(2.))
                .text_xs()
                .bg(Tone::Surface.hsla(cx))
                .text_color(Tone::Muted.hsla(cx))
                .border_t_1()
                .border_color(Tone::Border.hsla(cx))
                .child(text)
                .into_any_element(),
        )
    }
}
