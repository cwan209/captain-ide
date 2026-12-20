//! The app around the frame: native menus (the Edit menu makes ⌘C/⌘V/⌘Z work in every text
//! field, as macOS users expect), ⌘N, ⌘K, quit, and the window keeping its place between runs.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction, actions};

use super::nav::{self, GoBack, GoForward, GoHome};
use super::routes::Route;

actions!(captain, [NewTask, Search, Settings, Quit]);

#[cfg(target_os = "macos")]
pub const KEYS: [&str; 4] = ["cmd-n", "cmd-k", "cmd-q", "cmd-,"];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 4] = ["ctrl-n", "ctrl-k", "ctrl-q", "ctrl-,"];

/// Menus, app-level keys and their handlers. Call after `nav::install`.
pub fn install(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(KEYS[0], NewTask, None),
        KeyBinding::new(KEYS[1], Search, None),
        KeyBinding::new(KEYS[2], Quit, None),
        KeyBinding::new(KEYS[3], Settings, None),
    ]);
    cx.on_action(|_: &NewTask, cx| nav::go(Route::NewTask, cx));
    cx.on_action(|_: &Settings, cx| nav::go(Route::Settings, cx));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Search, cx| {
        // The front window; the first one when none is active (headless tests, a just-opened app).
        if let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) {
            // Deferred: the key that fired this is still being handled inside that window.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| super::palette::open(window, cx));
            });
        }
    });
    cx.set_menus([
        Menu::new("Captain").items([
            MenuItem::action("设置…", Settings),
            MenuItem::separator(),
            MenuItem::action("退出 Captain", Quit),
        ]),
        Menu::new("编辑").items([
            MenuItem::os_action("撤销", Undo, OsAction::Undo),
            MenuItem::os_action("重做", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("剪切", Cut, OsAction::Cut),
            MenuItem::os_action("复制", Copy, OsAction::Copy),
            MenuItem::os_action("粘贴", Paste, OsAction::Paste),
            MenuItem::os_action("全选", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("前往").items([
            MenuItem::action("主页", GoHome),
            MenuItem::action("后退", GoBack),
            MenuItem::action("前进", GoForward),
            MenuItem::separator(),
            MenuItem::action("搜索任务…", Search),
            MenuItem::action("新任务…", NewTask),
        ]),
    ]);
}
