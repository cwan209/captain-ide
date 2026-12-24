//! What ⌘V and a drop from Finder give the program in the pane. A terminal carries text only, so an
//! image on the clipboard goes as the key that makes the program fetch it itself, and files go as
//! their paths, which Claude Code turns into attached images.

use std::path::Path;

use alacritty_terminal::term::TermMode;
use gpui_kit::prelude::*;
use gpui_kit::{ClipboardEntry, ExternalPaths, Window};

use super::{Shared, TermPane};
use crate::term::keys::{self, Key, KeyPress, Mods};

impl TermPane {
    /// Gives the program the files dropped on it. Without it they go on to whatever holds the pane:
    /// Captain's panel puts them in its input box.
    #[must_use]
    pub const fn taking_files(mut self) -> Self {
        self.takes_files = true;
        self
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        // Files copied in Finder come with their bare names as text, which open nothing.
        let files = item.entries.iter().find_map(|e| match e {
            ClipboardEntry::ExternalPaths(p) => Some(typed(p.paths())),
            _ => None,
        });
        let mut sh = self.shared.borrow_mut();
        if let Some(text) = files.or_else(|| item.text()) {
            sh.paste(&text);
        } else if item
            .entries
            .iter()
            .any(|e| matches!(e, ClipboardEntry::Image(_)))
        {
            sh.paste_image();
        }
        drop(sh);
        cx.notify();
    }

    pub(super) fn drop_files(
        &mut self,
        files: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.shared.borrow_mut().paste(&typed(files.paths()));
        cx.notify();
    }
}

impl Shared {
    fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bracketed = self.screen.mode().contains(TermMode::BRACKETED_PASTE);
        self.send_typed(&keys::paste(text, bracketed));
    }

    /// Ctrl+V: Claude Code's own key for the image on the clipboard. Not for a plain shell, where
    /// it makes the next key literal; a program that asked for the kitty keys is not one.
    fn paste_image(&mut self) {
        let modes = self.modes();
        let agent = self.source.as_ref().is_some_and(|s| s.run_id().is_some());
        let ctrl_v = KeyPress {
            key: Key::Char('v'),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
            text: None,
            repeat: false,
        };
        if (agent || modes.kitty != 0)
            && let Some(bytes) = keys::encode(&ctrl_v, modes)
        {
            self.send_typed(&bytes);
        }
    }
}

/// Paths as other Mac terminals type them: escaped for a shell, each with a space after it.
fn typed<P: AsRef<Path>>(paths: &[P]) -> String {
    paths
        .iter()
        .map(|p| p.as_ref().to_string_lossy())
        // A line break in a name would press Enter in a shell.
        .filter(|p| !p.chars().any(char::is_control))
        .fold(String::new(), |mut out, path| {
            for c in path.chars() {
                if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/._-+,:@%=".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push(' ');
            out
        })
}

#[cfg(test)]
mod tests {
    use super::typed;

    #[test]
    fn paths_are_typed_so_a_shell_reads_them_back() {
        assert_eq!(
            typed(&["/a/截屏 1 (2).png", "/b/it's.txt", "/c/x\nrm.png"]),
            "/a/截屏\\ 1\\ \\(2\\).png /b/it\\'s.txt "
        );
    }
}
