//! What macOS gives every window and app, and people press without thinking: ⌘W, ⌘M, ⌃⌘F, ⌘H and ⌥⌘H.
//! gpui brings none of them, so they did nothing here, and there was no 窗口 menu (real keys, 12/25).
//! Closing the window ends nothing: agents and the shells go on, and the Dock icon brings it back.

use gpui_kit::{App, KeyBinding, Menu, MenuItem, Window, actions};

use crate::t;
use crate::term::splits;

actions!(
    captain_window,
    [
        CloseWindow,
        Minimize,
        Zoom,
        FullScreen,
        HideApp,
        HideOthers,
        ShowAll
    ]
);

/// The same on Linux, where only the tests run: with other keys there they could not see that ⌘W took
/// the key of the terminal panes.
pub const KEYS: [&str; 5] = ["cmd-w", "cmd-m", "ctrl-cmd-f", "cmd-h", "cmd-alt-h"];

pub(super) fn install(cx: &mut App) {
    // In a terminal it closes the pane, and a binding goes before the listener that does so.
    let elsewhere = format!("!{}", splits::CONTEXT);
    cx.bind_keys([
        KeyBinding::new(KEYS[0], CloseWindow, Some(&elsewhere)),
        KeyBinding::new(KEYS[1], Minimize, None),
        KeyBinding::new(KEYS[2], FullScreen, None),
        KeyBinding::new(KEYS[3], HideApp, None),
        KeyBinding::new(KEYS[4], HideOthers, None),
    ]);
    cx.on_action(|_: &CloseWindow, cx| front(cx, Window::remove_window));
    cx.on_action(|_: &Minimize, cx| front(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| front(cx, |w| w.zoom_window()));
    cx.on_action(|_: &FullScreen, cx| front(cx, |w| w.toggle_fullscreen()));
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
}

/// Runs `f` on the front window; with none open there is nothing to do.
fn front(cx: &mut App, f: fn(&mut Window)) {
    if let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) {
        // Deferred: the key that fired this is still being handled inside that window.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| f(window));
        });
    }
}

/// The part of the Quoll menu above 退出.
pub(super) fn hiding() -> [MenuItem; 3] {
    [
        MenuItem::action(t!("隐藏 Quoll", "Hide Quoll"), HideApp),
        MenuItem::action(t!("隐藏其他", "Hide Others"), HideOthers),
        MenuItem::action(t!("全部显示", "Show All"), ShowAll),
    ]
}

pub(super) fn menu() -> Menu {
    Menu::new(t!("窗口", "Window")).items([
        MenuItem::action(t!("最小化", "Minimize"), Minimize),
        MenuItem::action(t!("缩放", "Zoom"), Zoom),
        MenuItem::action(
            t!("进入或退出全屏", "Enter or Exit Full Screen"),
            FullScreen,
        ),
        MenuItem::separator(),
        MenuItem::action(t!("关闭窗口", "Close Window"), CloseWindow),
    ])
}
