//! The only way demo views pick status colours (Luke's rule: red = needs you, green = success,
//! everything else greyscale). G1's framework line turns this into the app-wide token set.
use gpui_kit::{App, Hsla, component::ActiveTheme as _};

/// Background for commented plan text: a grey, so it never reads as a status.
#[must_use]
pub fn comment_highlight(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.14)
}
