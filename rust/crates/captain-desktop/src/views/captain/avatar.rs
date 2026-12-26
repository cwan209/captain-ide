//! Who is speaking, as a round picture beside their messages (Luke 12/22: "这个消息栏的 Captain
//! 和你能不能做成头像那种？"): Captain is the app icon's quoll peeking over an edge (Luke 12/25), the
//! person the first letter of their account name on the blue of their bubbles.

use std::sync::{Arc, LazyLock};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Image, ImageFormat, Rems, SharedString, TestSupportExt as _, Window, div, img,
    rems,
};

use super::chat::Who;
use crate::ui::{quoll, tone::Tone};

/// As tall as a bubble of one line, so both start and end together (Luke 12/25). In rems: the
/// bubble grows with the text size, and a face of 30 px stayed small near its top.
const SIZE: Rems = rems(2.5);

/// The app icon's drawing, made for this size first: few, large shapes that stay apart at 30 px.
static QUOLL: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("avatar.svg").to_vec(),
    ))
});

static INITIAL: LazyLock<Option<SharedString>> =
    LazyLock::new(|| initial(&std::env::var("USER").unwrap_or_default()).map(SharedString::from));

/// The letter that stands for an account name.
fn initial(name: &str) -> Option<String> {
    name.chars()
        .find(|c| c.is_alphabetic())
        .map(|c| c.to_uppercase().collect())
}

/// The picture of `who`, beside the `group`th run of messages. Its name is one hover away.
pub fn avatar(who: Who, group: usize, cx: &App) -> AnyElement {
    let circle = circle(who.label(), group);
    match who {
        Who::Captain => circle
            .child(img(Arc::clone(&QUOLL)).size_full().rounded_full())
            .into_any_element(),
        Who::You => circle
            .flex()
            .items_center()
            .justify_center()
            .bg(Tone::Series(0).hsla(cx))
            // Light on the light theme's deep blue, dark on the dark theme's pale one.
            .text_color(Tone::Background.hsla(cx))
            .text_base()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .map(|d| match INITIAL.clone() {
                Some(letter) => d.child(letter),
                None => d.child(Icon::new(IconName::User)),
            })
            .into_any_element(),
    }
}

/// Quoll's while it thinks, beside its empty bubble: the face looks about.
pub fn thinking(group: usize, window: &Window) -> AnyElement {
    circle(Who::Captain.label(), group)
        .child(quoll::thinking(SIZE.to_pixels(window.rem_size())))
        .into_any_element()
}

fn circle(name: &'static str, group: usize) -> impl IntoElement + ParentElement + Styled {
    div()
        .id(SharedString::from(format!("captain-avatar-{group}")))
        .test_support()
        .aria_label(name)
        .flex_none()
        .size(SIZE)
        .rounded_full()
        .overflow_hidden()
        .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
}

/// The room of one, beside the messages after a run's first.
pub fn space() -> AnyElement {
    div().flex_none().w(SIZE).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::initial;

    #[test]
    fn the_letter_is_the_first_one_in_the_account_name() {
        assert_eq!(initial("ada.l").as_deref(), Some("A"));
        assert_eq!(initial("_7bob").as_deref(), Some("B"));
        assert_eq!(initial("小明").as_deref(), Some("小"));
        assert_eq!(initial("501"), None);
        assert_eq!(initial(""), None);
    }
}
