//! A click on highlighted words opens their thread, with the replies under the first comment.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Entity, MouseButton, TestAppContext, WindowHandle, base::Root, point, px,
};

use super::data::{Anchor, Comment, Field, Thread};
use super::page::PlanPage;
use super::page_tests::{self, calls, open, plan};

pub(super) const MD_QUOTE: &str = "重试三次";

fn comment(id: &str, author: &str, body: &str) -> Comment {
    Comment {
        id: id.into(),
        author: author.into(),
        body: body.into(),
        ..Comment::default()
    }
}

/// The plan with one open thread on 重试三次: Luke's comment and Captain's answer.
pub(super) fn with_thread(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<Root>,
    Entity<PlanPage>,
    Entity<crate::store::Store>,
) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    d.threads = vec![Thread {
        spot: None,
        id: "th_1".into(),
        task_id: "t_0001".into(),
        field: Field::PlanProse,
        quote: MD_QUOTE.into(),
        anchor: Some(Anchor { start: 5, end: 9 }),
        label: None,
        state: "open".into(),
        comments: vec![
            comment("c_1", "user", "五次吧"),
            comment("c_2", "captain", "改成五次了，失败时也会写日志"),
        ],
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    (handle, page, store)
}

/// Where the quoted words are on the page: (first character, last character).
pub(super) fn quote_points(
    page: &Entity<PlanPage>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> (
    gpui_kit::Point<gpui_kit::Pixels>,
    gpui_kit::Point<gpui_kit::Pixels>,
) {
    window.render_frame(cx);
    let md = page.read(cx).data.doc.as_ref().unwrap().markdown.clone();
    let at = md.find(MD_QUOTE).unwrap();
    let caret = |offset, side| {
        let at = page.read(cx).doc.bounds_at(offset, side, cx);
        at.expect("the plan was painted")
    };
    let from = caret(at, CaretAffinity::Downstream);
    let to = caret(at + MD_QUOTE.len(), CaretAffinity::Upstream);
    (
        point(from.origin.x + px(1.), from.center().y),
        point(to.origin.x - px(1.), to.center().y),
    )
}

#[gpui_kit::test]
fn clicking_highlighted_words_opens_the_thread_with_replies(cx: &mut TestAppContext) {
    let (handle, page, store) = with_thread(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, to) = quote_points(&page, window, cx);
        let mid = point((from.x + to.x) / 2., from.y);
        window.pointer_down(mid, MouseButton::Left, cx);
        window.pointer_up(mid, MouseButton::Left, cx);
        window.render_frame(cx);
        assert!(window.find_by_label("你：五次吧").visible());
        let mine = window.find_by_label("你：五次吧").bounds();
        let answer = window.find_by_label("Quoll：改成五次了，失败时也会写日志");
        assert!(answer.visible());
        assert!(
            answer.bounds().top() > mine.top(),
            "Quoll's reply sits under mine"
        );
    })
    .unwrap();
    // The reply box takes focus once the click is done.
    cx.update_window(handle.into(), |_, window, cx| {
        window.input("好，谢谢", cx);
        window.click("plan-reply-send", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let reply = calls(cx, &store, "comment.reply");
    assert_eq!(reply.len(), 1, "{reply:?}");
    assert_eq!(reply[0].params["threadId"], "th_1");
    assert_eq!(reply[0].params["body"], "好，谢谢");
    assert!(
        cx.update(|cx| page.read(cx).thread.is_some()),
        "the thread stays open for the next answer"
    );
}

#[gpui_kit::test]
fn escape_closes_and_resolve_resolves(cx: &mut TestAppContext) {
    let (handle, page, store) = with_thread(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-card-th_1", cx);
        window.render_frame(cx);
        assert!(
            window.find("plan-thread").visible(),
            "a card opens its thread too"
        );
    })
    .unwrap();
    let press = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(handle.into(), |_, window, cx| {
            f(window, cx);
            window.press("escape", cx);
        })
        .unwrap();
        cx.update(|cx| {
            let p = page.read(cx);
            (p.thread.is_some(), p.reply.read(cx).value().to_string())
        })
    };
    let written = press(cx, &|w, cx| w.input("半句", cx));
    assert_eq!(written, (true, "半句".into()), "one key does not lose it");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-reply-cancel", cx);
        window.render_frame(cx);
        window.click("plan-card-th_1", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert!(!press(cx, &|_, _| {}).0, "nothing written: it shuts");
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("plan-card-th_1", cx);
        window.render_frame(cx);
        window.click("plan-reply-resolve", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "comment.resolve").len(), 1);
}

#[gpui_kit::test]
fn clicking_highlighted_words_puts_the_cursor_in_the_reply_box(cx: &mut TestAppContext) {
    let (handle, page, _) = with_thread(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, to) = quote_points(&page, window, cx);
        let mid = point((from.x + to.x) / 2., from.y);
        window.pointer_down(mid, MouseButton::Left, cx);
        window.pointer_up(mid, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let input = page.read(cx).reply.clone();
        assert!(
            gpui_kit::Focusable::focus_handle(input.read(cx), cx).is_focused(window),
            "typing goes into the reply box right away"
        );
    })
    .unwrap();
}

/// Mac mini check: a long thread opened at its top, so the newest answer sat below the fold.
#[gpui_kit::test]
fn a_long_thread_shows_its_newest_comment(cx: &mut TestAppContext) {
    let (handle, page, _) = with_thread(cx);
    let threads = cx.update(|cx| page.read(cx).data.threads.clone());
    let long = |n: usize| {
        let mut d = page_tests::plan();
        d.threads = threads.clone();
        d.threads[0].comments = (0..n)
            .map(|i| {
                comment(
                    &format!("c_{i}"),
                    "captain",
                    &format!("第 {i} 条：{}", "很长的解释。".repeat(8)),
                )
            })
            .collect();
        d
    };
    let d = long(8);
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-card-th_1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let newest_in_view = |cx: &mut TestAppContext, i: usize| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let pop = window.find("plan-thread-list").bounds();
            let last = window
                .find(gpui_kit::SharedString::from(format!(
                    "plan-thread-comment-{i}"
                )))
                .bounds();
            last.bottom() <= pop.bottom() + px(1.) && last.top() >= pop.top() - px(1.)
        })
        .unwrap()
    };
    assert!(newest_in_view(cx, 7), "opened at the newest comment");
    // Captain answers while the thread is open: the list follows it.
    let d = long(9);
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    assert!(newest_in_view(cx, 8), "the new answer is in view");
}

/// Clicking beside the box, another thread or 解决 dropped what was written (12/22).
#[gpui_kit::test]
fn unsent_words_stay_until_they_are_sent_or_cancelled(cx: &mut TestAppContext) {
    let (handle, page, store) = with_thread(cx);
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let written = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let p = page.read(cx);
            (p.thread.is_some(), p.reply.read(cx).value().to_string())
        })
    };
    let kept = (true, "再想想".to_owned());
    act(cx, &|w, cx| w.click("plan-card-th_1", cx));
    act(cx, &|w, cx| w.input("再想想", cx));
    act(cx, &|w, cx| {
        let at = w.find("plan-column").bounds().bottom_right() - point(px(8.), px(8.));
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    });
    assert_eq!(written(cx), kept, "a click beside it");
    act(cx, &|w, cx| w.click("plan-reply-resolve", cx));
    assert_eq!(written(cx), kept, "resolve");
    assert!(calls(cx, &store, "comment.resolve").is_empty());
    act(cx, &|w, cx| {
        page.update(cx, |p, cx| {
            p.open_thread("th_2", w, cx);
        });
    });
    assert_eq!(written(cx), kept, "another thread");
    act(cx, &|w, _| {
        assert!(w.find("plan-notice").label().unwrap().contains("没发出"));
    });
    act(cx, &|w, cx| w.click("plan-reply-cancel", cx));
    assert_eq!(written(cx), (false, String::new()), "cancelled");
}
