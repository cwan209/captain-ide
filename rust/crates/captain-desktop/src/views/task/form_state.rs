//! What an open form of [`super::forms_view`] waits for. It closes once its calls went through: closed
//! before that, a stopped daemon or a version conflict lost everything typed (exploratory test
//! 12/22).

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use super::menu::calls::Call;

/// Told how a form's calls ended, `Err` with why. Whether the form showed it: one the person has
/// closed cannot.
pub type Tell = Rc<dyn Fn(Result<(), String>, &mut Window, &mut App) -> bool>;

/// Where a form's calls go, in order.
pub type FormSend = Rc<dyn Fn(Vec<Call>, Tell, &mut Window, &mut App)>;

#[derive(Debug, Default)]
pub(super) struct FormState {
    sending: bool,
    closed: bool,
    /// Why the last try failed.
    pub(super) refused: Option<String>,
}

impl FormState {
    pub(super) const fn closed(&mut self) {
        self.closed = true;
    }
}

pub(super) fn close(state: &Entity<FormState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, _| s.closed());
    window.close_dialog(cx);
}

/// Sends the form's calls, then closes it, or shows in it why they failed.
pub(super) fn send(
    state: &Entity<FormState>,
    calls: Vec<Call>,
    to: &FormSend,
    window: &mut Window,
    cx: &mut App,
) {
    let busy = state.update(cx, |s, _| {
        s.refused = None;
        std::mem::replace(&mut s.sending, true)
    });
    if busy {
        return;
    }
    let state = state.clone();
    let tell: Tell = Rc::new(move |result, window, cx| {
        let done = result.is_ok();
        let open = state.update(cx, |s, _| {
            s.sending = false;
            s.refused = result.err();
            !s.closed
        });
        if open && done {
            close(&state, window, cx);
        }
        window.refresh();
        open
    });
    to(calls, tell, window, cx);
}

pub(super) fn new(cx: &mut App) -> Entity<FormState> {
    cx.new(|_| FormState::default())
}
