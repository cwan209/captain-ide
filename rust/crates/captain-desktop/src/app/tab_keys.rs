//! ⌘1, ⌘2, … switch the task page's tabs in the order the bar shows them (Luke 12/23), whatever
//! has the keyboard: the terminal and the text boxes leave ⌘ keys to the app. On any other page
//! they do nothing.

use gpui_kit::{Action, App, KeyBinding};

use super::nav;
use super::routes::{Route, TaskTab};

/// ⌘ on macOS, Ctrl where the app is only built for tests. One per digit, so a page that gets
/// another tab has its key already.
#[cfg(target_os = "macos")]
pub const KEYS: [&str; 9] = [
    "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 9] = [
    "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9",
];

/// The tab at this place in the bar, from 0.
#[derive(Debug, Clone, PartialEq, Eq, Action)]
#[action(namespace = captain, no_json)]
pub struct ShowTab(usize);

/// Binds the keys. Called by `nav::install`.
pub fn install(cx: &mut App) {
    cx.bind_keys(
        KEYS.iter()
            .enumerate()
            .map(|(i, k)| KeyBinding::new(k, ShowTab(i), None)),
    );
    nav::on_page_key(cx, |show: &ShowTab, cx| {
        let Route::Task { id, .. } = nav::navigator(cx).read(cx).current().clone() else {
            return;
        };
        let main = nav::store(cx).read(cx).data().root_of(&id) == id;
        if let Some(tab) = TaskTab::shown(main).nth(show.0) {
            nav::go(Route::Task { id, tab }, cx);
        }
    });
}

/// What a tab's key does on a main task's page or a subtask's, for the tooltip that names the key.
#[must_use]
pub fn show(tab: TaskTab, main: bool) -> Option<ShowTab> {
    let at = TaskTab::shown(main).position(|t| t == tab)?;
    (at < KEYS.len()).then_some(ShowTab(at))
}
