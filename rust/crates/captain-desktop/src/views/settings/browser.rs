//! "打开浏览器" for a task (Luke 12/20: the real Chrome window first, the in-app canvas later).
//! The task page and the task menu call this; the daemon's shared browser (§20) starts the tree's
//! Chrome, the same session its agents use. Whether that Chrome has a window is the daemon's
//! `browser.headed` setting, so with it off the page says how to turn it on instead of starting a
//! Chrome the person cannot see.

use serde_json::json;

use super::Settings;
use crate::t;
use crate::views::Call;

/// What the entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Open {
    Call(Call),
    /// The browser runs without a window: tell the person, with a button to the settings file.
    Headless(String),
}

/// Opens a tab on `url` (a blank page when empty) in the task tree's Chrome.
#[must_use]
pub fn open(settings: &Settings, task_id: &str, url: &str) -> Open {
    if !settings.browser_headed() {
        return Open::Headless(
            t!(
                "浏览器现在在后台跑，看不到窗口：在 config.json 里把 browser.headed 设成 true \
                 （下次启动 Chrome 时生效）",
                "The browser runs in the background with no window: set browser.headed to true \
                 in config.json (takes effect the next time Chrome starts)"
            )
            .to_owned(),
        );
    }
    let url = if url.trim().is_empty() {
        "about:blank"
    } else {
        url.trim()
    };
    Open::Call(Call::new(
        "browser.open",
        json!({"taskId": task_id, "url": url}),
    ))
}

/// Shown while the daemon starts Chrome: a cold start takes seconds, and with nothing on screen
/// the click looked lost. It stays until the outcome replaces it.
#[must_use]
pub fn opening() -> &'static str {
    t!("正在打开浏览器…", "Opening the browser…")
}

/// The outcome once `browser.open` answered.
#[must_use]
pub fn opened() -> &'static str {
    t!("浏览器已打开", "Browser opened")
}

/// Whether `notice` is a waiting line (they end in `…`), which must not fade before the outcome
/// arrives: archiving a tree of busy agents outlasted it.
#[must_use]
pub fn is_pending(notice: &str) -> bool {
    notice.ends_with('…')
}
