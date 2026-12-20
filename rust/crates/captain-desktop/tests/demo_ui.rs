//! Headless UI integration tests of the G0-b demo: real pointer and key events through GPUI's
//! test platform, checked against the app's own state.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
// Helpers outside #[test] fns are not test code to clippy; this whole file is.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::demo::{DemoApp, sample};
use gpui_kit::{
    AppContext as _, Context, Entity, MouseButton, TestAppContext, Window, WindowHandle,
    base::Root,
    component::text::CaretAffinity,
    point, px, size,
    test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
};

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<DemoApp>) {
    cx.update(gpui_kit::init);
    let mut app = None;
    let window = cx.open_window(
        size(px(1100.), px(720.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| DemoApp::new(window, cx));
            app = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (window, app.expect("the window ran its builder"))
}

fn find(hay: &str, needle: &str) -> std::ops::Range<usize> {
    let at = hay.find(needle).expect("needle in sample");
    at..at + needle.len()
}

#[gpui_kit::test]
fn selecting_plan_text_comments_and_highlights_its_source_range(cx: &mut TestAppContext) {
    let (handle, app) = open(cx);
    let quote = find(sample::PLAN, "指数退避，最多重试 3 次");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let text = app.read(cx).plan.read(cx).text_state().clone();
        let caret = |offset, affinity| {
            text.read(cx)
                .bounds_for_source_offset(offset, affinity)
                .expect("the plan text was painted")
        };
        let from = caret(quote.start, CaretAffinity::Downstream);
        let to = caret(quote.end, CaretAffinity::Upstream);
        let (from, to) = (
            point(from.origin.x + px(1.), from.center().y),
            point(to.origin.x - px(1.), to.center().y),
        );
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
        assert_eq!(text.read(cx).selected_source_range(), Some(quote.clone()));

        window.click("comment-input", cx);
        window.input("为什么是 3 次？", cx);
        window.click("comment-add", cx);
        assert_eq!(window.find("comment-status").label(), Some("已评论 #1"));
        assert_eq!(
            text.read(cx).selected_source_range(),
            None,
            "selection cleared"
        );
        let card = window.find_by_label("指数退避，最多重试 3 次: 为什么是 3 次？");
        assert!(card.visible());
    })
    .unwrap();
    cx.update(|cx| {
        let plan = app.read(cx).plan.read(cx);
        let c = &plan.book().comments()[0];
        assert_eq!(c.range, Some(quote.clone()));
        assert_eq!(&sample::PLAN[quote.clone()], c.quote);
        // The highlight is set on the rendered text the source range maps to.
        let rendered = plan.text_state().read(cx).rendered_text();
        let shown = rendered
            .range_for_source(quote.clone())
            .expect("source renders");
        assert_eq!(&rendered.as_str()[shown], "指数退避，最多重试 3 次");
    });
}

#[gpui_kit::test]
fn commenting_without_a_selection_says_what_to_do(cx: &mut TestAppContext) {
    let (handle, app) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("comment-input", cx);
        window.input("x", cx);
        window.click("comment-add", cx);
        assert_eq!(
            window.find("comment-status").label(),
            Some("先在左边选中计划里的文字")
        );
    })
    .unwrap();
    cx.update(|cx| assert!(app.read(cx).plan.read(cx).book().comments().is_empty()));
}

#[gpui_kit::test]
fn diff_tab_shows_both_sides(cx: &mut TestAppContext) {
    let (handle, app) = open(cx);
    cx.update_window(handle.into(), |_, window: &mut Window, cx| {
        window.render_frame(cx);
        window.click("tab-diff", cx);
    })
    .unwrap();
    cx.update(|cx| {
        let diff = app.read(cx).diff.read(cx).state().read(cx);
        assert_eq!(diff.files().len(), 1);
        assert_eq!(diff.mode(), gpui_kit::component::diff::DiffMode::Split);
    });
}
