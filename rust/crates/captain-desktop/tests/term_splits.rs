//! Headless tests of split panes: ⌘D / ⇧⌘D / ⌘W with real key events, and that a closed pane is
//! dropped (its run detaches, its take-over is handed back).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use captain_desktop::term::split::{Axis, Node};
use captain_desktop::term::splits::TermSplits;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
    test::TestWindowExt as _,
};

fn fed_pane(cx: &mut Context<TermSplits>) -> Entity<TermPane> {
    let connect: Connect = Box::new(|_, _| Ok(Source::fed()));
    cx.new(|cx| TermPane::new("fed".into(), connect, cx))
}

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<TermSplits>) {
    cx.update(gpui_kit::init);
    let mut splits = None;
    let window = cx.open_window(
        size(px(900.), px(500.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| {
                let first = fed_pane(cx);
                let handle = first.read(cx).focus_handle().clone();
                window.focus(&handle, cx);
                TermSplits::new(first).with_factory(Box::new(|_, cx| Some(fed_pane(cx))))
            });
            splits = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    (window, splits.expect("the window ran its builder"))
}

#[gpui_kit::test]
fn cmd_d_splits_and_cmd_w_closes(cx: &mut TestAppContext) {
    let (win, splits) = open(cx);
    cx.update_window(win.into(), |_, w, cx| {
        w.press("cmd-d", cx);
        w.press("cmd-shift-d", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (layout, closing) = cx.update(|cx| {
        let s = splits.read(cx);
        (s.layout().clone(), s.panes()[2].downgrade())
    });
    assert_eq!(
        layout.root,
        Node::Split(
            Axis::Row,
            vec![
                Node::Pane(0),
                Node::Split(Axis::Column, vec![Node::Pane(1), Node::Pane(2)])
            ]
        ),
        "⌘D right of the first, then ⇧⌘D below the new (focused) one"
    );
    cx.update_window(win.into(), |_, w, cx| w.press("cmd-w", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(splits.read(cx).layout().panes(), vec![0, 1]);
        assert!(closing.upgrade().is_none(), "the closed pane was dropped");
    });
    cx.update_window(win.into(), |_, w, cx| {
        w.press("cmd-w", cx);
        w.press("cmd-w", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(splits.read(cx).layout().panes().len(), 1, "the last stays"));
}
