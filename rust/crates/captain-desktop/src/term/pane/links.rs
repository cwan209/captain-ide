//! ⌘ + pointer over an address or a path underlines it, ⌘-click opens it (`term/link.rs`,
//! `ui::open_path`), also while the program has mouse reporting on; OSC 52 text from the program
//! goes to the clipboard while the person is in the pane, never read back.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Modifiers, ModifiersChangedEvent, Pixels, Point, SharedString, Window,
};

use super::TermPane;
use crate::term::link;
use crate::ui::open_path;

/// Where the pane's relative paths start, asked when one is clicked.
pub(super) struct Roots(Box<RootsFn>);

type RootsFn = dyn Fn(&App) -> Vec<PathBuf>;

impl std::fmt::Debug for Roots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Roots")
    }
}

/// How long a notice about an opened file stays over the program's last row.
const NOTICE_FOR: Duration = Duration::from_secs(5);

impl TermPane {
    /// The folders a relative path in the output is looked for in, first one first. Without it
    /// only absolute paths open.
    #[must_use]
    pub fn with_roots(mut self, roots: impl Fn(&App) -> Vec<PathBuf> + 'static) -> Self {
        self.set_roots(roots);
        self
    }

    pub fn set_roots(&mut self, roots: impl Fn(&App) -> Vec<PathBuf> + 'static) {
        self.roots = Some(Roots(Box::new(roots)));
    }

    /// [`TermPane::with_roots`] for a program that works in one folder.
    #[must_use]
    pub fn in_dir(self, dir: &str) -> Self {
        let dir = PathBuf::from(dir);
        self.with_roots(move |_| vec![dir.clone()])
    }

    /// Updates the hovered link; true if it changed (repaint).
    pub(super) fn hover_link(&mut self, pos: Point<Pixels>, mods: Modifiers) -> bool {
        let mut sh = self.shared.borrow_mut();
        let now = if mods.platform {
            let (col, row) = sh.cell_at(pos);
            link::target_at(&sh.screen, col, row).map(|(_, cells)| cells)
        } else {
            None
        };
        let changed = sh.link != now;
        sh.link = now;
        changed
    }

    /// ⌘ goes down or up with the pointer resting on a link.
    pub(super) fn modifiers_changed(
        &mut self,
        ev: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = window.mouse_position();
        let inside = {
            let sh = self.shared.borrow();
            let (cols, rows) = sh.screen.size();
            let at = pos - sh.origin;
            at.x >= Pixels::ZERO
                && at.y >= Pixels::ZERO
                && at.x < sh.cell.width * f32::from(cols)
                && at.y < sh.cell.height * f32::from(rows)
        };
        let mods = if inside {
            ev.modifiers
        } else {
            Modifiers::default()
        };
        if self.hover_link(pos, mods) {
            cx.notify();
        }
    }

    /// ⌘-click: opens what is under the pointer. True if there was something: the program then
    /// sees none of the click.
    pub(super) fn click_link(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let target = {
            let sh = self.shared.borrow();
            let (col, row) = sh.cell_at(pos);
            link::target_at(&sh.screen, col, row)
        };
        let Some((target, _)) = target else {
            return false;
        };
        let roots = self.roots.as_ref().map_or_else(Vec::new, |r| (r.0)(cx));
        let opened = open_path::open(target, roots, cx);
        cx.spawn(async move |this, cx| {
            let Some((text, _)) = opened.await else {
                return;
            };
            let text = SharedString::from(text);
            let shown = this.update(cx, |p, cx| {
                p.notice = Some(text.clone());
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |p, cx| {
                if p.notice.as_ref() == Some(&text) {
                    p.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        true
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
