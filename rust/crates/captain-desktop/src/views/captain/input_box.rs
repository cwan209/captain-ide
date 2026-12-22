//! The input box under the conversation: the message being quoted, the images waiting to go, the
//! text with the list `@` opens, and the button that adds images.

use gpui_kit::component::h_flex;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, TestSupportExt as _, div};

use super::picker::{self, Picker};
use super::quote::QuoteBar;
use super::tray::Tray;
use crate::store::Store;
use crate::t;
use crate::ui::parts;

pub fn render(
    input: &Entity<TextareaState>,
    tray: &Entity<Tray>,
    quote: &Entity<QuoteBar>,
    picker: &Entity<Picker>,
    store: &Entity<Store>,
    cx: &App,
) -> impl IntoElement + use<> {
    let (paste, pick) = (tray.clone(), tray.clone());
    let text = Textarea::new(input)
        .token(picker::token(store))
        .on_paste(move |item, _, cx| paste.update(cx, |t, cx| t.paste(item, cx)));
    div()
        .id("captain-input")
        .test_support()
        .aria_label(t!("跟 Captain 说", "Talk to Captain"))
        .p_2()
        .child(quote.clone())
        .child(tray.clone())
        .child(
            h_flex()
                .gap_2()
                .items_end()
                .child(Picker::around(picker, text))
                .child(
                    parts::secondary("captain-image", t!("图片", "Image"), cx)
                        .tooltip(t!(
                            "加图片：也可以直接 ⌘V 粘贴截图，或把图片拖进来",
                            "Add images. You can also paste a screenshot with ⌘V or drop images here"
                        ))
                        .on_click(move |_, _, cx| pick.update(cx, |_, cx| Tray::pick(cx))),
                ),
        )
}
