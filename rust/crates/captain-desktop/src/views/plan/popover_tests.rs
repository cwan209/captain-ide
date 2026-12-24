//! The comment popover: it opens at the selected words, and clicking highlighted words opens their
//! thread with the replies under the first comment.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Entity, MouseButton, TestAppContext, WindowHandle, base::Root, point, px,
};

use super::data::{Anchor, Comment, Field, Thread};
use super::page::PlanPage;
use super::page_tests::{self, calls, open, plan};

const MD_QUOTE: &str = "重试三次";

fn comment(id: &str, author: &str, body: &str) -> Comment {
    Comment {
        id: id.into(),
        author: author.into(),
        body: body.into(),
        ..Comment::default()
    }
}

/// The plan with one open thread on 重试三次: Luke's comment and Captain's answer.
fn with_thread(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<Root>,
    Entity<PlanPage>,
    Entity<crate::store::Store>,
) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    d.threads = vec![Thread {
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
fn quote_points(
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
fn selecting_words_opens_the_box_under_them(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    let sel = cx
        .update_window(handle.into(), |_, window, cx| {
            let (from, to) = quote_points(&page, window, cx);
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.pointer_up(to, MouseButton::Left, cx);
            window.render_frame(cx);
            (from, to)
        })
        .unwrap();
    // The view reports a selection after it paints; the popover shows on the next frame.
    let (from, to) = sel;
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let pop = window.find("plan-pop").bounds();
        assert!(
            pop.top() >= to.y,
            "the box {pop:?} sits under the words at {to:?}"
        );
        assert!(
            (pop.left() - from.x).abs() < px(400.),
            "the box {pop:?} is beside the words, not in the column"
        );
        // The box has focus: typing goes straight in.
        window.input("五次吧", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].params["quote"], MD_QUOTE);
    assert_eq!(add[0].params["body"], "五次吧");
    assert_eq!(add[0].params["taskId"], "t_0001");
    assert_eq!(add[0].params["field"], "plan_prose");
    assert_eq!(add[0].params["prefix"], "先做后端，");
    assert!(
        cx.update(|cx| page.read(cx).pop.is_none()),
        "sent: the box closes"
    );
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
        window.click("plan-pop-send", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let reply = calls(cx, &store, "comment.reply");
    assert_eq!(reply.len(), 1, "{reply:?}");
    assert_eq!(reply[0].params["threadId"], "th_1");
    assert_eq!(reply[0].params["body"], "好，谢谢");
    assert!(
        cx.update(|cx| page.read(cx).pop.is_some()),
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
            window.find("plan-pop").visible(),
            "a card opens its thread too"
        );
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.press("escape", cx);
    })
    .unwrap();
    assert!(cx.update(|cx| page.read(cx).pop.is_none()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("plan-card-th_1", cx);
        window.render_frame(cx);
        window.click("plan-pop-resolve", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "comment.resolve").len(), 1);
}

#[gpui_kit::test]
fn a_drag_over_highlighted_words_comments_instead_of_opening_the_thread(cx: &mut TestAppContext) {
    let (handle, page, _) = with_thread(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, to) = quote_points(&page, window, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
    let pop = cx.update(|cx| page.read(cx).pop.clone());
    assert!(matches!(pop, Some(super::popover::Pop::New(_))), "{pop:?}");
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
        let input = page.read(cx).pop_input.clone();
        assert!(
            gpui_kit::Focusable::focus_handle(input.read(cx), cx).is_focused(window),
            "typing goes into the reply box right away"
        );
    })
    .unwrap();
}

/// Mac mini check of #728: near the window's bottom the box was pushed up over the words.
#[gpui_kit::test]
fn near_the_bottom_the_box_opens_above_the_words(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let lead = "前面的话。\n\n".repeat(11);
    let prose = format!("{lead}先做后端，重试三次再报错");
    let mut d = plan();
    let doc = d.doc.as_mut().unwrap();
    doc.markdown = doc.markdown.replace("先做后端，重试三次再报错", &prose);
    doc.plan.as_mut().unwrap().prose.clone_from(&prose);
    let extra = lead.lines().count();
    doc.sections[2].line += extra;
    let start = lead.encode_utf16().count() + 5;
    d.threads = vec![Thread {
        id: "th_1".into(),
        task_id: "t_0001".into(),
        field: Field::PlanProse,
        quote: MD_QUOTE.into(),
        anchor: Some(Anchor {
            start,
            end: start + 4,
        }),
        label: None,
        state: "open".into(),
        comments: (0..4)
            .map(|i| {
                comment(
                    &format!("c_{i}"),
                    "user",
                    "这一段要再想想，失败时到底怎么办",
                )
            })
            .collect(),
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, to) = quote_points(&page, window, cx);
        let height = window.viewport_size().height;
        assert!(
            from.y > height * 0.6,
            "the words sit low: {from:?} in {height:?}"
        );
        let mid = point((from.x + to.x) / 2., from.y);
        window.pointer_down(mid, MouseButton::Left, cx);
        window.pointer_up(mid, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, _) = quote_points(&page, window, cx);
        let pop = window.find("plan-pop").bounds();
        assert!(
            pop.bottom() <= from.y - px(4.),
            "the box {pop:?} is above the words at {from:?}, not over them"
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
            let pop = window.find("plan-pop-thread").bounds();
            let last = window
                .find(gpui_kit::SharedString::from(format!(
                    "plan-pop-comment-{i}"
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
            (p.pop.is_some(), p.pop_input.read(cx).value().to_string())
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
    act(cx, &|w, cx| w.click("plan-pop-resolve", cx));
    assert_eq!(written(cx), kept, "resolve");
    assert!(calls(cx, &store, "comment.resolve").is_empty());
    act(cx, &|w, cx| {
        page.update(cx, |p, cx| {
            p.start(super::comments::Draft::Node("t_0002".into()), w, cx);
        });
    });
    assert_eq!(written(cx), kept, "another box");
    act(cx, &|w, _| {
        assert!(w.find("plan-notice").label().unwrap().contains("没发出"));
    });
    act(cx, &|w, cx| w.click("plan-pop-close", cx));
    assert_eq!(written(cx), (false, String::new()), "cancelled");
}

/// The plan's writer changed it while the person wrote: the comment was dropped (12/22).
#[gpui_kit::test]
fn a_comment_being_written_follows_its_words(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        page.update(cx, |p, cx| {
            let at = p
                .data
                .doc
                .as_ref()
                .unwrap()
                .markdown
                .find(MD_QUOTE)
                .unwrap();
            p.open_new(at..at + MD_QUOTE.len(), None, window, cx);
        });
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.input("五次吧", cx);
    })
    .unwrap();
    let change = |cx: &mut TestAppContext, from: &str, to: &str| {
        cx.update(|cx| {
            page.update(cx, |p, cx| {
                let mut d = p.data.clone();
                let doc = d.doc.as_mut().unwrap();
                assert!(doc.markdown.contains(from));
                doc.markdown = doc.markdown.replacen(from, to, 1);
                p.show(d, cx);
            });
        });
        cx.run_until_parked();
    };
    let words = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let p = page.read(cx);
            let Some(super::popover::Pop::New(r)) = p.pop.clone() else {
                panic!("the box closed");
            };
            let md = &p.data.doc.as_ref().unwrap().markdown;
            (md[r].to_owned(), p.pop_input.read(cx).value().to_string())
        })
    };
    let kept = "五次吧".to_owned();
    change(cx, MD_QUOTE, &format!("最后{MD_QUOTE}"));
    assert_eq!(words(cx), (MD_QUOTE.to_owned(), kept.clone()));
    change(cx, MD_QUOTE, "不重试");
    assert_eq!(words(cx), (String::new(), kept.clone()));
    // Sending needs words to be about; the box says so and keeps the text.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(calls(cx, &store, "comment.add").is_empty());
    assert_eq!(words(cx), (String::new(), kept));
}

/// Real Claude, 12/25: the page says selecting words is how to comment, but in what a task's agent is
/// told no box opened, and the words typed next were lost.
#[gpui_kit::test]
fn words_of_what_an_agent_is_told_can_be_commented(cx: &mut TestAppContext) {
    const TOLD: &str = "接口改成先查缓存。";
    let (h, page, store) = open(cx);
    let mut d = plan();
    d.nodes[1].brief = format!("\n{TOLD}");
    let doc = d.doc.as_mut().unwrap();
    doc.sections.push(super::data::Section {
        task_id: "t_0002".into(),
        field: Field::Brief,
        line: doc.markdown.matches('\n').count() + 1,
        col: 0,
    });
    doc.markdown = format!("{}\n\n{TOLD}\n", doc.markdown);
    // As `fetch.rs` does. Without it this test passed while no comment ever had its words.
    super::table::rows::prose_only(doc, "t_0001");
    assert!(!doc.markdown.contains(TOLD));
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    let mut act = |f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    act(&|w, cx| w.click("table-says-t_0002", cx));
    act(&|w, cx| {
        let told = w.find("table-told-t_0002").bounds();
        let from = point(told.left() + px(1.), told.center().y);
        let to = point(told.right() - px(1.), told.center().y);
        w.pointer_down(from, MouseButton::Left, cx);
        w.pointer_move(to, Some(MouseButton::Left), cx);
        w.pointer_up(to, MouseButton::Left, cx);
    });
    act(&|w, cx| {
        assert!(w.find("plan-pop").visible());
        w.input("缓存多久？", cx);
        w.press("enter", cx);
    });
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].params["quote"], TOLD);
    assert_eq!(add[0].params["body"], "缓存多久？");
    assert_eq!(add[0].params["taskId"], "t_0002");
    assert_eq!(add[0].params["field"], "brief");
}
