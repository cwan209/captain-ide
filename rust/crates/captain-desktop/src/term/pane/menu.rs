//! The pane's right-click menu (DESKTOP-PLAN §4, `ui::menu`): copy, paste, find. No one-key
//! shortcuts: every letter typed in a terminal belongs to the program; the items show their ⌘ keys
//! in the label instead.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Window};

use super::TermPane;
use crate::t;
use crate::ui::menu::{Menu, Pick};

impl TermPane {
    /// The menu as it stands now: copy is greyed out without a selection.
    pub(super) fn menu(&self) -> Rc<Menu> {
        let selected = self.shared.borrow().screen.selection_text().is_some();
        Rc::new(
            Menu::new()
                .item("copy", t!("复制  ⌘C", "Copy  ⌘C"), None)
                .disabled(!selected)
                .item("paste", t!("粘贴  ⌘V", "Paste  ⌘V"), None)
                .separator()
                .item("find", t!("查找  ⌘F", "Find  ⌘F"), None),
        )
    }

    /// Runs a picked item on this pane, which takes focus so a paste lands here.
    pub(super) fn menu_pick(cx: &mut Context<Self>) -> Pick {
        let pane = cx.entity().downgrade();
        Rc::new(move |id, window: &mut Window, cx: &mut App| {
            let _ = pane.update(cx, |p, cx| {
                window.focus(&p.focus, cx);
                match id {
                    "copy" => p.copy(cx),
                    "paste" => p.paste(cx),
                    "find" => p.open_find(window, cx),
                    _ => {}
                }
            });
        })
    }
}
