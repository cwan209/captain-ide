//! Keys that switch tasks (Luke 12/23), whatever has the keyboard: ⌥⌘↑ / ⌥⌘↓ go to the row above
//! or below in the sidebar. GPUI runs key bindings before a terminal sees the key.

use gpui_kit::{App, Global, KeyBinding, WeakEntity, actions};

use super::nav;
use crate::views::sidebar::view::Sidebar;

actions!(captain, [TaskAbove, TaskBelow]);

/// ⌘ on macOS, Ctrl where the app is only built for tests.
#[cfg(target_os = "macos")]
pub const KEYS: [&str; 2] = ["cmd-alt-up", "cmd-alt-down"];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 2] = ["ctrl-alt-up", "ctrl-alt-down"];

#[derive(Default)]
struct Keys {
    /// It knows the order its rows are in.
    sidebar: Option<WeakEntity<Sidebar>>,
}

impl Global for Keys {}

/// Binds the keys. Called by `nav::install`.
pub fn install(cx: &mut App) {
    cx.set_global(Keys::default());
    cx.bind_keys([
        KeyBinding::new(KEYS[0], TaskAbove, None),
        KeyBinding::new(KEYS[1], TaskBelow, None),
    ]);
    cx.on_action(|_: &TaskAbove, cx| beside(false, cx));
    cx.on_action(|_: &TaskBelow, cx| beside(true, cx));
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
