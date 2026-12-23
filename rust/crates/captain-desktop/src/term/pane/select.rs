//! Selecting text with the mouse beyond the pane: the pointer leaves it, the selection goes on, and
//! above or below it the screen scrolls along. The pane's own listeners only hear the pointer over
//! it, so the selection stopped at the edge, and a button let go outside was never noticed.

use std::time::Duration;

use alacritty_terminal::grid::Scroll;
use gpui_kit::{
    App, Context, DispatchPhase, Entity, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Task, Window,
};

use super::{Shared, TermPane};

/// Between two scrolls while the pointer rests outside.
const EVERY: Duration = Duration::from_millis(50);
/// Lines per scroll at most, however far away the pointer is.
const FASTEST: i32 = 8;

/// A selection being made.
#[derive(Debug, Default)]
pub(super) struct Drag {
    scrolling: Option<Task<()>>,
}

/// Hears the pointer in the whole window while a selection is being made. Called while painting.
pub(super) fn follow(pane: &Entity<TermPane>, window: &mut Window, cx: &App) {
    if pane.read(cx).selecting.is_none() {
        return;
    }
    let moved = pane.downgrade();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            let _ = moved.update(cx, |p, cx| match ev.pressed_button {
                Some(MouseButton::Left) => p.drag_to(ev.position, cx),
                _ => p.selecting = None,
            });
        }
    });
    let up = pane.downgrade();
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
        // After the pane's own listener, which must still see that this was a selection.
        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
            let _ = up.update(cx, |p, _| p.selecting = None);
        }
    });
}

/// How far to scroll for a pointer at `y`: a line for each one it is above (+) or below (-).
fn lines_out(sh: &Shared, y: Pixels) -> i32 {
    let line = f32::from(sh.cell.height).max(1.0);
    let at = f32::from(y - sh.origin.y) / line;
    let rows = f32::from(sh.screen.size().1);
    #[allow(clippy::cast_possible_truncation)]
    let out = if at < 0.0 {
        (-at).ceil() as i32
    } else if at > rows {
        -((at - rows).ceil() as i32)
    } else {
        0
    };
    out.clamp(-FASTEST, FASTEST)
}

impl TermPane {
    fn drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.selecting else {
            return;
        };
        drag.scrolling = None;
        let out = lines_out(&self.shared.borrow(), pos.y);
        self.select_to(pos, 0);
        cx.notify();
        if out == 0 {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            while this
                .update(cx, |p, cx| {
                    p.select_to(pos, out);
                    cx.notify();
                })
                .is_ok()
            {
                cx.background_executor().timer(EVERY).await;
            }
        });
        if let Some(drag) = &mut self.selecting {
            drag.scrolling = Some(task);
        }
    }

    fn select_to(&self, pos: Point<Pixels>, scroll: i32) {
        let mut sh = self.shared.borrow_mut();
        if scroll != 0 {
            sh.screen.scroll(Scroll::Delta(scroll));
        }
        let (col, row) = sh.cell_at(pos);
        sh.screen.select_update(col, row);
    }
}
