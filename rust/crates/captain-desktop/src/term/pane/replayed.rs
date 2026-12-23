//! An ended run's last screen in a pane, with a line under it that says so.

use captain_client::TermEvent;
use gpui_kit::Context;

use super::{Shared, TermPane};

impl TermPane {
    /// Feeds `events` and puts `note` under what they drew. At the bottom of the pane instead, it
    /// pushed the few lines of a run that failed at once out at the top: the pane looked empty.
    pub fn feed_ended(&mut self, events: Vec<TermEvent>, note: &str, cx: &mut Context<Self>) {
        let mut note = Some(note).filter(|n| !n.is_empty());
        for ev in events {
            if matches!(ev, TermEvent::Ended { .. })
                && let Some(note) = note.take()
            {
                let line = below(&self.shared.borrow(), note);
                self.feed(TermEvent::Output(line), cx);
            }
            self.feed(ev, cx);
        }
    }
}

/// Plain attributes, the row under the last one with text (a program stopped at a question still
/// shows it above), the note in reverse video: a dim line was overlooked (Mac mini 12/22).
fn below(sh: &Shared, note: &str) -> Vec<u8> {
    let lines = sh.screen.probe().lines;
    let used = lines.iter().rposition(|l| !l.trim().is_empty());
    let go = used.map_or_else(|| "\x1b[H".to_owned(), |y| format!("\x1b[{};1H\r\n", y + 1));
    format!("\x1b[0m{go}\x1b[7m{note}\x1b[0m\r\n").into_bytes()
}
