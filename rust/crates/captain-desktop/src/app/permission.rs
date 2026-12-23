//! Whether macOS shows Captain's notifications. GPUI posts them and never says that macOS threw them
//! away: the Mac mini listed Captain as denied, and nobody had noticed (12/23).

use std::sync::mpsc::{Receiver, channel};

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
