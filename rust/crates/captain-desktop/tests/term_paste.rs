//! ⌘V and a drop on a terminal pane: an image or a file reaches the program in a form it can use.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use captain_client::TermEvent;
use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Context, Entity,
    ExternalPaths, FileDropEvent, Image, ImageFormat, InputEvent as _, TestAppContext,
    WindowHandle, base::Root, px, size, test::TestWindowExt as _,
};

/// Modes as programs set them: bracketed paste, and the kitty keys Claude Code asks for.
const BRACKETED: &str = "\x1b[?2004h";
const KITTY: &str = "\x1b[>1u";

struct Open {
    win: WindowHandle<Root>,
    typed: Arc<Mutex<Vec<u8>>>,
}

fn open(cx: &mut TestAppContext, modes: &str) -> Open {
    cx.update(gpui_kit::init);
    let typed = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&typed);
    let mut pane: Option<Entity<TermPane>> = None;
    let win = cx.open_window(
        size(px(800.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(move |_, _| Ok(Source::fed_recording(sink)));
            let view = cx.new(|cx| TermPane::new("test".into(), connect, cx).taking_files());
            window.focus(&view.read(cx).focus_handle().clone(), cx);
            pane = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
    let bytes = modes.as_bytes().to_vec();
    pane.unwrap()
        .update(cx, |p, cx| p.feed(TermEvent::Output(bytes), cx));
    cx.run_until_parked();
    Open { win, typed }
}

impl Open {
    fn paste(&self, cx: &mut TestAppContext, item: ClipboardItem) -> String {
        cx.update(|cx| cx.write_to_clipboard(item));
        cx.update_window(self.win.into(), |_, w, cx| w.press("cmd-v", cx))
            .unwrap();
        self.take()
    }

    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.typed.lock().unwrap())).unwrap()
    }
}

fn image() -> ClipboardItem {
    ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, b"\x89PNG".to_vec()))
}

#[gpui_kit::test]
fn an_image_goes_to_claude_as_its_own_paste_key(cx: &mut TestAppContext) {
    let pane = open(cx, &format!("{BRACKETED}{KITTY}"));
    assert_eq!(pane.paste(cx, image()), "\x1b[118;5u");
}

#[gpui_kit::test]
fn an_image_leaves_a_plain_shell_alone(cx: &mut TestAppContext) {
    let pane = open(cx, BRACKETED);
    assert_eq!(pane.paste(cx, image()), "");
    let words = ClipboardItem::new_string("ls".into());
    assert_eq!(pane.paste(cx, words), "\x1b[200~ls\x1b[201~");
}

/// Finder puts the bare names beside the paths; the names alone open nothing.
#[gpui_kit::test]
fn files_copied_in_finder_paste_as_paths(cx: &mut TestAppContext) {
    let pane = open(cx, BRACKETED);
    let paths = [PathBuf::from("/a/x 1.png"), PathBuf::from("/a/y.txt")];
    let item = ClipboardItem {
        entries: vec![
            ClipboardEntry::ExternalPaths(ExternalPaths(paths.into_iter().collect())),
            ClipboardEntry::String(ClipboardString::new("x 1.png\ny.txt".into())),
        ],
    };
    assert_eq!(
        pane.paste(cx, item),
        "\x1b[200~/a/x\\ 1.png /a/y.txt \x1b[201~"
    );
}

#[gpui_kit::test]
fn a_dropped_file_goes_in_as_its_path_even_right_after_typing(cx: &mut TestAppContext) {
    let pane = open(cx, BRACKETED);
    let position = cx
        .update_window(pane.win.into(), |_, w, cx| {
            w.press("a", cx);
            assert!(w.last_input_was_keyboard());
            let position = w.find("term-pane").bounds().center();
            let paths = ExternalPaths([PathBuf::from("/a/shot.png")].into_iter().collect());
            let entered = FileDropEvent::Entered { position, paths };
            w.dispatch_event(entered.to_platform_input(), cx);
            position
        })
        .unwrap();
    cx.run_until_parked();
    pane.take();
    cx.update_window(pane.win.into(), |_, w, cx| {
        w.render_frame(cx);
        w.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    })
    .unwrap();
    assert_eq!(pane.take(), "\x1b[200~/a/shot.png \x1b[201~");
}
