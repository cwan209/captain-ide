//! Whether macOS shows Captain's notifications. GPUI posts them and never says that macOS threw them
//! away: the Mac mini listed Captain as denied, and nobody had noticed (12/23). The settings page
//! says it for as long as it is so, and the app says it once.

use std::sync::mpsc::{Receiver, channel};

use crate::t;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
use crate::ui::saved;

/// Asks macOS; the answer comes on another thread. The very first time macOS asks the person, and
/// it comes once they answered. Only for a program in a `.app`: outside one macOS ends the process.
#[must_use]
pub fn ask() -> Receiver<bool> {
    let (tx, rx) = channel();
    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::NSError;
        use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

        let answer = RcBlock::new(move |granted: Bool, _: *mut NSError| {
            let _ = tx.send(granted.as_bool());
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &answer,
            );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = tx.send(true);
    rx
}

/// Whether macOS throws the notifications away.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Denied(pub bool);

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for Denied {}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[must_use]
pub fn is_denied(cx: &gpui_kit::App) -> bool {
    cx.try_global::<Denied>().is_some_and(|d| d.0)
}

/// Where the person allows them.
pub const SYSTEM_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

#[must_use]
pub fn words() -> &'static str {
    t!(
        "macOS 不允许 Captain 发通知，有事等你时你收不到提醒",
        "macOS does not let Captain notify you, so you get no word when something waits for you"
    )
}

/// Looks it up for the running app. Not outside a `.app`, nor in a test, which installs no
/// [`super::closed::File`].
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn look(cx: &mut gpui_kit::App) {
    use gpui_kit::AppContext as _;

    use super::closed;

    if !cx.has_global::<closed::File>() || !cfg!(target_os = "macos") || !closed::is_bundled() {
        return;
    }
    let answer = ask();
    let answer = cx.background_spawn(async move { answer.recv() });
    cx.spawn(async move |cx| {
        if let Ok(allowed) = answer.await {
            cx.update(|cx| found(allowed, cx));
        }
    })
    .detach();
}

/// Takes the answer in. The strip says a denial once, until it was allowed in between.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn found(allowed: bool, cx: &mut gpui_kit::App) {
    cx.set_global(Denied(!allowed));
    cx.refresh_windows();
    let Some(said) = cx
        .try_global::<super::closed::File>()
        .map(|f| f.0.with_file_name("desktop-notify-denied.json"))
    else {
        return;
    };
    if allowed {
        let _ = std::fs::remove_file(said);
    } else if !said.exists() {
        saved::write(&said, &true);
        let how = t!(
            "。到设置页可以打开",
            ". The settings page leads to the switch"
        );
        super::strip::failed(format!("{}{how}", words()), cx);
    }
}
