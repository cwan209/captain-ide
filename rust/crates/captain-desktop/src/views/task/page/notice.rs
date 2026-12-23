//! The task page's notice line in the tab bar: how the last action went.

use gpui_kit::prelude::*;
use gpui_kit::{Context, TestSupportExt as _, div};

use super::TaskPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::settings::browser;

/// How long a success notice stays in the tab bar.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(8);

impl TaskPage {
    /// How a pick on the detail title's menu went, on the notice line.
    pub(in crate::views::task) fn say(
        &mut self,
        text: String,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        let tone = if failed { Tone::NeedsYou } else { Tone::Muted };
        // Empty words take a waiting line away.
        self.notice = (!text.is_empty()).then(|| (text.into(), tone));
        cx.notify();
        self.fade_notice(cx);
    }

    /// A success notice goes after a while: left up, it read as the task's state long after
    /// the fact (#631). A failure stays until it is closed or the next action.
    pub(super) fn fade_notice(&self, cx: &mut Context<Self>) {
        let Some((text, Tone::Muted)) = self.notice.clone() else {
            return;
        };
        if browser::is_pending(&text) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(t, _)| *t == text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn notice_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.notice.clone().map(|(text, tone)| {
            parts::closable(
                "task-notice",
                div()
                    .id("task-notice")
                    .test_support()
                    .aria_label(text.clone())
                    .px_2()
                    .text_xs()
                    // A failure is there to be read, and it can be closed.
                    .map(|d| {
                        if tone == Tone::NeedsYou {
                            d.whitespace_normal().line_clamp(4)
                        } else {
                            d.truncate()
                        }
                    })
                    .text_color(tone.hsla(cx))
                    .tooltip(parts::whole(text.clone()))
                    .child(text),
                tone == Tone::NeedsYou,
                cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }),
                cx,
            )
        })
    }
}
