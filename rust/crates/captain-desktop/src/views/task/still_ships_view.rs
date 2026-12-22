//! The dialog for [`super::still_ships`]. Ids are `ships-*` for the driver.

use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, SharedString, TestSupportExt as _, Window, div};

use super::menu::calls::Call;
use super::still_ships::{StillShips, words};
use crate::t;
use crate::ui::parts;

/// Shown once `call` went through.
pub fn open(s: &StillShips, call: &Call, window: &mut Window, cx: &mut App) {
    let words = words(call, s);
    let undo = SharedString::from(s.undo.clone());
    window.open_dialog(cx, move |dialog, _, cx| {
        let copy = undo.to_string();
        dialog
            .title(words.title)
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().child(words.text.clone()))
                    .child(
                        parts::card(cx)
                            .id("ships-undo")
                            .test_support()
                            .aria_label(undo.clone())
                            .p_2()
                            .text_sm()
                            .child(undo.clone()),
                    ),
            )
            .footer(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        parts::secondary("ships-copy", t!("复制命令", "Copy command"), cx)
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        parts::primary("ships-keep", t!("留着改动", "Keep the changes"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}
