//! The pane's status line: why the screen is not live (attach failed, the daemon went away and the
//! pane is reconnecting, the run ended). Without it a failed attach was just a black pane.

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Rems, SharedString, div, px, rems};

use super::TermPane;
use crate::ui::tone::Tone;

/// The strip's height, which an ended screen leaves free.
/// In rems: it holds one line of text at the person's size.
pub(super) const STRIP_H: Rems = rems(25. / 16.);

impl TermPane {
    /// A line along the bottom of the pane while there is something to say; neutral colours,
    /// because a lost connection or an ended run is information, not something the person owes.
    pub(super) fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // What a ⌘-click did goes over the status for a few seconds.
        let (id, text) = match &self.notice {
            Some(n) => ("term-notice", n.clone()),
            None => (
                "term-status",
                SharedString::from(self.shared.borrow().status.clone()?),
            ),
        };
        Some(
            div()
                .id(id)
                .test_support()
                .aria_label(text.clone())
                .absolute()
                .bottom(px(0.))
                .left(px(0.))
                .right(px(0.))
                .h(STRIP_H)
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

    /// An invisible element whose label says what reached the pane: the attach size, snapshots,
    /// output bytes, whether a source is live and the status. A black pane in a smoke screenshot
    /// then says which side went quiet.
    pub(super) fn render_diag(&self) -> AnyElement {
        let sh = self.shared.borrow();
        let p = &sh.perf;
        let attached = p
            .attached
            .map_or_else(|| "none".to_owned(), |(c, r)| format!("{c}x{r}"));
        let text = format!(
            "attach {attached} · snapshots {} (last {} B) · output {} B · source {} · screen {}x{} · status {}",
            p.snapshots.0,
            p.snapshots.1,
            p.bytes,
            if sh.source.is_some() { "yes" } else { "no" },
            sh.screen.size().0,
            sh.screen.size().1,
            sh.status.as_deref().unwrap_or("-"),
        );
        div()
            .id("term-diag")
            .test_support()
            .aria_label(text)
            .absolute()
            .size(px(0.))
            .into_any_element()
    }
}
