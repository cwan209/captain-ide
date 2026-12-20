//! The only way demo views pick status colours (Luke's rule: red = needs you, green = success,
//! everything else greyscale). G1's framework line turns this into the app-wide token set.
use gpui_kit::{App, Hsla, component::ActiveTheme as _};

use super::tree::layout::Tone;

#[must_use]
pub fn accent(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::NeedsYou => theme.danger,
        Tone::Success => theme.success,
        Tone::Neutral => theme.muted_foreground,
    }
}

/// Background for commented plan text: a grey, so it never reads as a status.
#[must_use]
pub fn comment_highlight(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.14)
}
