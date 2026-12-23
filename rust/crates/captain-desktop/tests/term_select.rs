//! Selecting text in the terminal pane with the mouse (words, lines, and out of the pane), and frames.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
// Helpers outside #[test] fns are not test code to clippy; this whole file is.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_client::TermEvent;
use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use gpui_kit::{
    AppContext as _, Context, Entity, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, Point, TestAppContext, WindowHandle,
    base::Root,
    point, px, size,
    test::{TestEventExt as _, TestWindowExt as _},
};

fn open(cx: &mut TestAppContext, output: &str) -> (WindowHandle<Root>, Entity<TermPane>) {
    cx.update(gpui_kit::init);
    let mut pane = None;
    let window = cx.open_window(
        size(px(800.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(|_, _| Ok(Source::fed()));
            let view = cx.new(|cx| TermPane::new("test".into(), connect, cx));
            pane = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let pane = pane.expect("the window ran its builder");
    draw(cx, window);
    let bytes = output.replace('\n', "\r\n").into_bytes();
    pane.update(cx, |p, cx| p.feed(TermEvent::Output(bytes), cx));
    cx.run_until_parked();
    (window, pane)
}

fn draw(cx: &mut TestAppContext, win: WindowHandle<Root>) {
    cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
}

/// The middle of a cell.
fn at(cx: &mut TestAppContext, pane: &Entity<TermPane>, col: f32, row: f32) -> Point<Pixels> {
    let cell = cx.update(|cx| pane.read(cx).shared.borrow().cell);
    point(cell.width * (col + 0.5), cell.height * (row + 0.5))
}

fn click(cx: &mut TestAppContext, win: WindowHandle<Root>, position: Point<Pixels>, times: usize) {
    cx.update_window(win.into(), |_, w, cx| {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: times,
            first_mouse: false,
        };
        w.dispatch_event(down.to_platform_input(), cx);
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: times,
        };
        w.dispatch_event(up.to_platform_input(), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn selected(cx: &mut TestAppContext, pane: &Entity<TermPane>) -> Option<String> {
    cx.update(|cx| pane.read(cx).shared.borrow().screen.selection_text())
}

#[gpui_kit::test]
fn a_double_click_takes_the_word_and_a_third_the_line(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "hello src/limit.ts world\nnext\n");
    let on = at(cx, &pane, 8.0, 0.0);
    click(cx, win, on, 1);
    assert_eq!(selected(cx, &pane), None);
    click(cx, win, on, 2);
    assert_eq!(selected(cx, &pane).as_deref(), Some("src/limit.ts"));
    click(cx, win, on, 3);
    assert_eq!(
        selected(cx, &pane).as_deref().map(str::trim_end),
        Some("hello src/limit.ts world")
    );
}

#[gpui_kit::test]
fn a_selection_goes_on_above_the_pane_and_scrolls_it(cx: &mut TestAppContext) {
    let out = "one more line\n".repeat(200);
    let (win, pane) = open(cx, &out);
    let start = at(cx, &pane, 3.0, 5.0);
    let left = Some(MouseButton::Left);
    cx.update_window(win.into(), |_, w, cx| {
        w.pointer_down(start, MouseButton::Left, cx);
    })
    .unwrap();
    draw(cx, win);
    let above = point(px(2.), px(-40.));
    cx.update_window(win.into(), |_, w, cx| w.pointer_move(above, left, cx))
        .unwrap();
    let offset = |cx: &mut TestAppContext| {
        cx.update(|cx| pane.read(cx).shared.borrow().screen.display_offset())
    };
    // It goes on while the pointer rests.
    let mut seen = 0;
    for _ in 0..4 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(60));
        cx.run_until_parked();
        let now = offset(cx);
        assert!(now > seen, "stopped at {seen}");
        seen = now;
    }
    draw(cx, win);
    let text = selected(cx, &pane).unwrap_or_default();
    assert!(text.lines().count() > 10, "{text}");

    // Let go outside: it is over.
    cx.update_window(win.into(), |_, w, cx| {
        w.pointer_up(above, MouseButton::Left, cx);
    })
    .unwrap();
    let ended = offset(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(offset(cx), ended);
}

#[gpui_kit::test]
fn a_frame_its_program_never_ends_shows_after_a_moment(cx: &mut TestAppContext) {
    let (_win, pane) = open(cx, "before\n\x1b[?2026hkilled");
    let row = |cx: &mut TestAppContext| {
        cx.update(|cx| pane.read(cx).shared.borrow().screen.probe().lines[1].clone())
    };
    assert_eq!(row(cx), "", "a frame is not shown half drawn");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(row(cx), "killed");
}
