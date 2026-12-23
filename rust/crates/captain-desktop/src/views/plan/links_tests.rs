//! What a link in a plan opens: an agent wrote both its words and its address.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestEventExt as _;
use gpui_kit::{AppContext as _, MouseButton, TestAppContext, point, px};

use super::page_tests::{open, plan};

#[gpui_kit::test]
fn a_plan_opens_web_pages_and_files_and_nothing_else(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let click = |link: &str, cx: &mut TestAppContext| {
        let mut data = plan();
        let doc = data.doc.as_mut().unwrap();
        doc.markdown = doc.markdown.replace("先做后端，重试三次再报错", link);
        cx.update(|cx| page.update(cx, |p, cx| p.show(data, cx)));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            let all = texts(w);
            let words = all.iter().find(|t| t.text() == "看这里").expect("the link");
            let at = words.bounds().origin + point(px(6.), px(8.));
            w.pointer_down(at, MouseButton::Left, cx);
            w.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| page.read(cx).notice.clone())
            .map(|(said, _)| said)
    };
    for bad in ["x-run:me", "ssh://a.b"] {
        let said = click(&format!("[看这里]({bad})"), cx).unwrap_or_default();
        assert!(said.contains(bad), "{said}");
        assert_eq!(cx.opened_url(), None);
    }
    let said = click("[看这里](file:///nowhere/run.command)", cx).unwrap_or_default();
    assert!(said.contains("/nowhere/run.command"), "{said}");
    assert_eq!(cx.opened_url(), None);
    click("[看这里](https://a.b/c)", cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.b/c"));
}
