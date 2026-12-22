//! The Captain panel's notice line.

use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, TestSupportExt as _, div};

use super::CaptainPanel;
use crate::ui::parts;
use crate::ui::tone::Tone;

impl CaptainPanel {
    /// How the last send, open or restart went.
    pub(super) fn notice_line(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        self.notice.clone().map(|(text, failed)| {
            let tone = if failed { Tone::Caution } else { Tone::Muted };
            parts::closable(
                "captain-notice",
                div()
                    .id("captain-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_sm()
                    .text_color(tone.hsla(cx))
                    .child(text),
                failed,
                cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }),
                cx,
            )
        })
    }
}
