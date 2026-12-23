//! What a program's output leaves to do, and the frame it may have left half drawn. A program
//! killed inside a synchronized update never ends it, and the pane stood still for good (12/23).

use std::time::Instant;

use captain_mux::screen::Output;
use gpui_kit::{Context, Task};

use super::{Shared, TermPane};

/// A frame that is not on the screen yet, and the wait for its end.
#[derive(Debug)]
pub(super) struct Held {
    until: Instant,
    _wait: Task<()>,
}

impl TermPane {
    pub(super) fn after_output(&mut self, cx: &mut Context<Self>) {
        self.flush_clipboard(cx);
        self.mind_frame(cx);
        cx.notify();
    }

    /// Shows a frame whose end does not come in time, as other terminals do.
    fn mind_frame(&mut self, cx: &mut Context<Self>) {
        let until = self.shared.borrow().screen.held_until();
        if self.frame.as_ref().map(|f| f.until) == until {
            return;
        }
        self.frame = until.map(|until| Held {
            until,
            _wait: cx.spawn(async move |this, cx| {
                let left = until.saturating_duration_since(Instant::now());
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |pane, cx| {
                    let mut sh = pane.shared.borrow_mut();
                    let out = sh.screen.let_go();
                    sh.took(out);
                    drop(sh);
                    pane.flush_clipboard(cx);
                    cx.notify();
                });
            }),
        });
    }
}

impl Shared {
    /// What the program asked of its terminal.
    pub(super) fn took(&mut self, out: Output) {
        // A run's questions are answered by the daemon's own screen; ours would answer
        // twice. A shell of the app's has only this one: vim took the dark background for
        // a light one, and programs that wait for an answer waited (12/23).
        if !out.reply.is_empty() && self.source.as_ref().is_some_and(|s| s.run_id().is_none()) {
            self.send(&out.reply);
        }
        if out.clipboard.is_some() {
            self.clipboard = out.clipboard;
        }
    }
}
