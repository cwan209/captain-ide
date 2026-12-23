//! Quitting ends what runs in Home's terminal and in the shells beside agents, so it asks first when something does. A shell at its
//! prompt is not asked about, as in Terminal.app.

use std::rc::{Rc, Weak};

use gpui_kit::{AnyWindowHandle, App, Global};

use super::shell;
use crate::ui::menu::{self, Item, Pick};
use crate::views::task::shells;
use crate::{t, tf};

/// The question on screen: its dialog holds the other end.
struct Asked(Weak<()>);

impl Global for Asked {}

/// Runs `leave`, after a yes if programs still run in the terminal.
pub fn ask_first(leave: fn(&mut App), cx: &mut App) {
    let running = shell::dock(cx).read(cx).running(cx) + shells::running(cx);
    let window: Option<AnyWindowHandle> =
        cx.active_window().or_else(|| cx.windows().first().copied());
    // With no window there is nowhere to ask, and ⌘Q must still work.
    let Some(window) = window.filter(|_| running > 0) else {
        leave(cx);
        return;
    };
    // ⌘Q again must not pile up questions.
    if cx
        .try_global::<Asked>()
        .is_some_and(|a| a.0.strong_count() > 0)
    {
        return;
    }
    let open = Rc::new(());
    cx.set_global(Asked(Rc::downgrade(&open)));
    let pick: Pick = Rc::new(move |_, _, cx| {
        // Kept by the dialog: once that is gone, ⌘Q asks again.
        drop(Rc::clone(&open));
        leave(cx);
    });
    let item = Item {
        id: "quit",
        label: t!("退出", "Quit").into(),
        key: None,
        disabled: false,
        why_disabled: None,
        confirm: Some(tf!(
            "终端里还有 {running} 个程序在跑，退出就会中断。确定要退出吗？",
            "{running} still running in the terminal. Quitting stops what runs there. Quit?"
        )),
        confirm_button: None,
    };
    // Deferred: the key that asked is still being handled inside that window.
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            menu::choose(&item, &pick, window, cx);
        });
    });
}
