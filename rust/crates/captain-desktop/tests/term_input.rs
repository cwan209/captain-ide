//! The input box under a terminal: ⏎ hands the whole trimmed message to the owner and clears.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::term::input_box::TermInput;
use gpui_kit::{
    AppContext as _, Context, TestAppContext, base::Root, px, size, test::TestWindowExt as _,
};

#[gpui_kit::test]
fn enter_sends_the_whole_message_and_clears(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let sent = Rc::new(RefCell::new(Vec::<String>::new()));
    let got = Rc::clone(&sent);
    let mut view = None;
    let win = cx.open_window(
        size(px(600.), px(120.)),
        |window, cx: &mut Context<Root>| {
            let v = cx.new(|cx| {
                TermInput::new(
                    "发消息",
                    Box::new(move |text, _, _| got.borrow_mut().push(text)),
                    window,
                    cx,
                )
            });
            view = Some(v.clone());
            Root::new(v, window, cx)
        },
    );
    let view = view.unwrap();
    cx.update_window(win.into(), |_, w, cx| {
        w.click("term-input", cx);
        w.input("  先跑测试 then fix  ", cx);
        w.press("enter", cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        *sent.borrow(),
        vec!["先跑测试 then fix".to_owned()],
        "empty box sends nothing"
    );
    cx.update(|cx| assert_eq!(view.read(cx).input.read(cx).value().as_ref(), ""));
}
