//! Keys that switch tasks (Luke 12/23), whatever has the keyboard: ⌥⌘↑ / ⌥⌘↓ go to the row above
//! or below in the sidebar, ⌃Tab to the task looked at before this one (see [`Recent`]). GPUI runs
//! key bindings before a terminal sees the key.

use std::time::Duration;

use gpui_kit::{App, BorrowAppContext as _, Global, KeyBinding, WeakEntity, actions};

use super::nav;
use super::recent::Recent;
use crate::views::sidebar::view::Sidebar;

actions!(captain, [TaskAbove, TaskBelow, LastTask, LastTaskBack]);

/// ⌘ on macOS, Ctrl where the app is only built for tests.
#[cfg(target_os = "macos")]
pub const KEYS: [&str; 4] = ["cmd-alt-up", "cmd-alt-down", "ctrl-tab", "ctrl-shift-tab"];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 4] = ["ctrl-alt-up", "ctrl-alt-down", "ctrl-tab", "ctrl-shift-tab"];

/// How often to look whether ⌃ is still held. An element is told of that only while something in
/// it has the keyboard, which a page just opened may not have.
const LOOK: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Keys {
    recent: Recent,
    /// It knows the order its rows are in.
    sidebar: Option<WeakEntity<Sidebar>>,
}

impl Global for Keys {}

/// Binds the keys. Called by `nav::install`.
pub fn install(cx: &mut App) {
    cx.set_global(Keys::default());
    cx.observe(&nav::navigator(cx), |nav, cx| {
        let route = nav.read(cx).current().clone();
        cx.global_mut::<Keys>().recent.saw(&route);
    })
    .detach();
    cx.bind_keys([
        KeyBinding::new(KEYS[0], TaskAbove, None),
        KeyBinding::new(KEYS[1], TaskBelow, None),
        KeyBinding::new(KEYS[2], LastTask, None),
        KeyBinding::new(KEYS[3], LastTaskBack, None),
    ]);
    nav::on_page_key(cx, |_: &TaskAbove, cx| beside(false, cx));
    nav::on_page_key(cx, |_: &TaskBelow, cx| beside(true, cx));
    nav::on_page_key(cx, |_: &LastTask, cx| last(false, cx));
    nav::on_page_key(cx, |_: &LastTaskBack, cx| last(true, cx));
}

/// The sidebar on screen; a new one is made when the language changes.
pub fn follow(sidebar: WeakEntity<Sidebar>, cx: &mut App) {
    cx.global_mut::<Keys>().sidebar = Some(sidebar);
}

fn beside(down: bool, cx: &mut App) {
    let sidebar = cx.global::<Keys>().sidebar.clone();
    if let Some(to) = sidebar.and_then(|s| s.upgrade()?.read(cx).beside(down, cx)) {
        nav::go(to, cx);
    }
}

fn last(back: bool, cx: &mut App) {
    let now = nav::navigator(cx).read(cx).current().clone();
    let store = nav::store(cx);
    let (to, first) = cx.update_global(|k: &mut Keys, cx| {
        let first = !k.recent.walking();
        (k.recent.step(store.read(cx).data(), &now, back), first)
    });
    if let Some(to) = to {
        nav::go(to, cx);
    }
    if first {
        settle_when_let_go(cx);
    }
}

fn settle_when_let_go(cx: &mut App) {
    let window = (cx.active_window()).or_else(|| cx.windows().first().copied());
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(LOOK).await;
            let held = window
                .and_then(|w| w.update(cx, |_, w, _| w.modifiers().control).ok())
                .unwrap_or(false);
            if !held {
                break;
            }
        }
        cx.update(|cx| cx.global_mut::<Keys>().recent.settle());
    })
    .detach();
}
