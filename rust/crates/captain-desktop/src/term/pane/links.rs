//! ⌘ + pointer over an OSC 8 link underlines it, ⌘-click opens it (web and mail links only,
//! `term/link.rs`); OSC 52 text from the program goes to the clipboard while the person is in the
//! pane, never read back.

use gpui_kit::prelude::*;
use gpui_kit::{ClipboardItem, Modifiers, Pixels, Point};

use super::TermPane;
use crate::term::link;

impl TermPane {
    /// Updates the hovered link; true if it changed (repaint).
    pub(super) fn hover_link(&mut self, pos: Point<Pixels>, mods: Modifiers) -> bool {
        let mut sh = self.shared.borrow_mut();
        let now = if mods.platform {
            let (col, row) = sh.cell_at(pos);
            link::link_at(&sh.screen, col, row)
                .filter(|(uri, _)| link::openable(uri))
                .map(|(_, range)| range)
        } else {
            None
        };
        let changed = sh.link != now;
        sh.link = now;
        changed
    }

    /// ⌘-click: opens the link under the pointer. True if the click was a link's.
    pub(super) fn click_link(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let uri = {
            let sh = self.shared.borrow();
            let (col, row) = sh.cell_at(pos);
            link::link_at(&sh.screen, col, row).map(|(uri, _)| uri)
        };
        match uri {
            Some(uri) if link::openable(&uri) => {
                cx.open_url(&uri);
                true
            }
            _ => false,
        }
    }

    /// Program → clipboard (OSC 52), only for the pane the person is in: a background agent
    /// must not replace what they copied.
    pub(super) fn flush_clipboard(&mut self, cx: &mut Context<Self>) {
        let text = self.shared.borrow_mut().clipboard.take();
        if let Some(text) = text
            && self.was_focused
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
}
