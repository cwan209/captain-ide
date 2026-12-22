//! Headless tests of split panes: ⌘D / ⇧⌘D / ⌘W with real key events, and that a closed pane is
//! dropped (its run detaches, its take-over is handed back).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_client::TermEvent;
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

/// Splitting used to cut the right side off a finished run's screen for good (C22, 12/22).
#[gpui_kit::test]
fn an_ended_full_screen_is_whole_again_after_a_split_closes(cx: &mut TestAppContext) {
    let (win, splits) = open(cx);
    let frame = |cx: &mut TestAppContext| {
        cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    frame(cx);
    let first = cx.update(|cx| splits.read(cx).panes()[0].clone());
    let (cols, rows) = cx.update(|cx| first.read(cx).shared.borrow().screen.size());
    let line = format!("start{}end", "-".repeat(usize::from(cols) - 8));
    let data = format!("\x1b[?1049h\x1b[2J\x1b[3;1H{line}").into_bytes();
    first.update(cx, |p, cx| {
        p.feed(TermEvent::Snapshot { data, cols, rows }, cx);
        let state = "exited".to_owned();
        p.feed(
            TermEvent::Ended {
                state,
                exit_code: Some(0),
            },
            cx,
        );
    });
    frame(cx);
    let look = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let sh = first.read(cx).shared.borrow();
            (f32::from(sh.cell.width), sh.screen.text(rows.into()))
        })
    };
    let (usual, _) = look(cx);
    cx.update_window(win.into(), |_, w, cx| w.press("cmd-d", cx))
        .unwrap();
    frame(cx);
    frame(cx);
    cx.update(|cx| assert_eq!(splits.read(cx).panes().len(), 2));
    cx.update_window(win.into(), |_, w, cx| w.press("cmd-w", cx))
        .unwrap();
    frame(cx);
    frame(cx);
    let (width, text) = look(cx);
    assert!((width - usual).abs() < 0.01, "{width} instead of {usual}");
    assert!(text.contains(&line), "{text}");
}
