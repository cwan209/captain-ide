//! Headless UI integration tests of the G0-b demo: real pointer and key events through GPUI's
//! test platform, checked against the app's own state.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
// Helpers outside #[test] fns are not test code to clippy; this whole file is.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::demo::{DemoApp, plan};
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
fn selecting_plan_text_comments_and_highlights_it(cx: &mut TestAppContext) {
    let (handle, app) = open(cx);
    let md = plan::markdown();
    let quote = find(&md, "最多重试 3 次");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let text = app.read(cx).plan.read(cx).text().clone();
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
    })
    .unwrap();
    // The selection is reported after the frame; the comment box then opens at the words.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-pop-input", cx);
        window.input("为什么是 3 次？", cx);
        window.click("plan-pop-send", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("plan-notice").label(), Some("评论已加"));
        // The fake store keeps the comment and lists it back: the page shows it as a card.
        assert!(
            window
                .find_by_label("最多重试 3 次：为什么是 3 次？")
                .visible()
        );
        // It is on its way: the bar says so until someone answers.
        let bar = window
            .find("plan-bar")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(bar.contains("评论"), "{bar}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn commenting_without_a_selection_says_what_to_do(cx: &mut TestAppContext) {
    let (handle, _) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // On the prose at the top: the task table below has its own menu.
        window.click_with_options(
            "plan-doc",
            gpui_kit::test::ClickOptions::new()
                .with_offset(gpui_kit::point(gpui_kit::px(40.), gpui_kit::px(40.)))
                .with_button(MouseButton::Right),
            cx,
        );
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("c", cx);
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let notice = window
            .find("plan-notice")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(notice.starts_with("先在计划正文里选中"), "{notice}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_plan_tab_shows_the_review_bar_and_task_table(cx: &mut TestAppContext) {
    let (handle, _) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window
            .find("plan-bar")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(bar.starts_with("计划等你批准 · 3 个子任务"), "{bar}");
        assert!(window.find_by_label("1 client 层加指数退避").visible());
    })
    .unwrap();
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
