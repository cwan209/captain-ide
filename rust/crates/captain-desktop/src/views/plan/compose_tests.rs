//! The box for a new comment at the head of the list: on the whole plan (Luke 12/24: "I have no place
//! to comment on the whole plan"), or on what was picked.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Entity, MouseButton, TestAppContext, WindowHandle, base::Root, point, px,
};

use super::compose::About;
use super::data::Field;
use super::page::PlanPage;
use super::page_tests::{calls, open, plan as small};
use super::parts_view_tests::open_demo;
use super::threads_tests::{MD_QUOTE, quote_points, with_thread};
use crate::demo::plan;

/// Drags over the quoted words.
fn select(handle: WindowHandle<Root>, page: &Entity<PlanPage>, cx: &mut TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        let (from, to) = quote_points(page, window, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_whole_plan_can_be_commented_on(cx: &mut TestAppContext) {
    for width in [1200., 800.] {
        let (handle, page, _) = open_demo(width, 900., cx);
        let run = |cx: &mut TestAppContext,
                   f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                f(window, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        // With room for the list its box is always there; else the rail's + brings it.
        let from = if width < 1000. {
            "plan-comment-whole"
        } else {
            "plan-note-input"
        };
        run(cx, &|w, cx| w.click(from, cx));
        run(cx, &|w, cx| {
            assert_eq!(w.find("plan-note-about").label(), Some("整份计划"));
            w.input("分成几层再给我看", cx);
        });
        run(cx, &|w, cx| w.click("plan-note-send", cx));
        page.read_with(cx, |p, _| {
            let t = p.data.threads.last().unwrap();
            assert_eq!(
                (
                    t.task_id.as_str(),
                    t.quote.as_str(),
                    t.comments[0].body.as_str()
                ),
                (plan::ROOT, "", "分成几层再给我看")
            );
            let card = p.talk.iter().find(|c| c.id == t.id).unwrap();
            assert_eq!(card.quote, "整份计划");
            assert!(!card.loose && !card.orphaned);
        });
        // It shows in the list, first of all. Over the text the list went when it was sent.
        if width < 1000. {
            run(cx, &|w, cx| w.click("plan-list-open", cx));
        }
        let id = page.read_with(cx, |p, _| p.data.threads.last().unwrap().id.clone());
        page.read_with(cx, |p, _| assert_eq!(p.talk[0].id, id));
        run(cx, &|w, _| {
            let card = w.find(gpui_kit::SharedString::from(format!("plan-card-{id}")));
            assert_eq!(card.label(), Some("整份计划：分成几层再给我看"));
        });
    }
}

#[gpui_kit::test]
fn selected_words_are_quoted_over_the_box_in_the_list(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    select(handle, &page, cx);
    // The view reports a selection after it paints.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("plan-note-about").label(), Some(MD_QUOTE));
        let (list, note) = (window.find("plan-column"), window.find("plan-note"));
        assert!(list.bounds().contains(&note.bounds().center()));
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
        cx.update(|cx| page.read(cx).about.is_none()),
        "sent: the box is about the whole plan again"
    );
}

#[gpui_kit::test]
fn a_drag_over_highlighted_words_comments_instead_of_opening_the_thread(cx: &mut TestAppContext) {
    let (handle, page, _) = with_thread(cx);
    select(handle, &page, cx);
    let (about, thread) = cx.update(|cx| {
        let p = page.read(cx);
        (p.about.clone(), p.thread.clone())
    });
    assert!(matches!(about, Some(About::Words(_))), "{about:?}");
    assert_eq!(thread, None);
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
            p.open_new(at..at + MD_QUOTE.len(), window, cx);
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
            let Some(About::Words(r)) = p.about.clone() else {
                panic!("about other words");
            };
            let md = &p.data.doc.as_ref().unwrap().markdown;
            (md[r].to_owned(), p.note.read(cx).value().to_string())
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
    let mut d = small();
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
        assert_eq!(w.find("plan-note-about").label(), Some(TOLD));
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

/// A comment begun on the whole plan goes to what is picked next, and the × takes it back. A thread
/// read meanwhile leaves it alone.
#[gpui_kit::test]
fn a_written_comment_goes_to_what_is_picked_next(cx: &mut TestAppContext) {
    let (h, page, store) = with_thread(cx);
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let state = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let p = page.read(cx);
            (p.about.clone(), p.note.read(cx).value().to_string())
        })
    };
    act(cx, &|w, cx| w.click("plan-note-input", cx));
    act(cx, &|w, cx| w.input("再想想", cx));
    act(cx, &|w, cx| w.click("table-talk-t_0002", cx));
    let on_task = Some(About::Task("t_0002".into()));
    assert_eq!(state(cx), (on_task.clone(), "再想想".to_owned()));
    act(cx, &|w, cx| w.click("plan-card-th_1", cx));
    act(cx, &|w, cx| w.press("escape", cx));
    assert_eq!(state(cx), (on_task, "再想想".to_owned()));
    act(cx, &|w, cx| w.click("plan-note-whole", cx));
    act(cx, &|w, cx| w.press("enter", cx));
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].params["taskId"], "t_0001");
    assert_eq!(add[0].params["field"], "node");
    assert_eq!(state(cx), (None, String::new()));
}

/// The list the person shut opens to write in, and shuts again when nothing was sent.
#[gpui_kit::test]
fn a_shut_list_opens_for_a_comment(cx: &mut TestAppContext) {
    let (h, page, _) = open(cx);
    let act = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    for sent in [false, true] {
        act(cx, &|w, cx| w.click("plan-list-shut", cx));
        select(h, &page, cx);
        act(cx, &|w, cx| {
            assert_eq!(w.find("plan-note-about").label(), Some(MD_QUOTE));
            w.input("五次吧", cx);
        });
        act(cx, &|w, cx| {
            w.press(if sent { "enter" } else { "escape" }, cx);
        });
        if !sent {
            let kept = cx.update(|cx| page.read(cx).note.read(cx).value().to_string());
            assert_eq!(kept, "五次吧", "one key does not throw it away");
            act(cx, &|w, cx| w.click("plan-note-cancel", cx));
        }
        act(cx, &|w, _| {
            assert_eq!(w.try_find("plan-column").is_some(), sent);
        });
        if !sent {
            act(cx, &|w, cx| w.click("plan-list-open", cx));
        }
    }
}

/// Words picked only to read or copy them do not stay the subject of the next comment.
#[gpui_kit::test]
fn a_press_in_the_plan_lets_go_of_words_nothing_was_written_about(cx: &mut TestAppContext) {
    let (h, page, _) = open(cx);
    for written in [false, true] {
        select(h, &page, cx);
        cx.run_until_parked();
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            if written {
                w.input("五次吧", cx);
            }
            let (from, _) = quote_points(&page, w, cx);
            let beside = point(from.x, from.y + px(60.));
            w.pointer_down(beside, MouseButton::Left, cx);
            w.pointer_up(beside, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        let about = cx.update(|cx| page.read(cx).about.clone());
        assert_eq!(about.is_some(), written, "{about:?}");
    }
}

/// While the words are selected the selection shows them; the mark takes over when it goes.
#[gpui_kit::test]
fn the_words_are_marked_once_their_selection_is_gone(cx: &mut TestAppContext) {
    let (h, page, _) = open(cx);
    select(h, &page, cx);
    cx.run_until_parked();
    let marked = |cx: &mut TestAppContext| {
        // Drawn: nothing is left to paint.
        cx.update_window(h.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.update(|cx| {
            let p = page.read(cx);
            assert!(!p.highlights_stale);
            p.words_to_mark(cx).is_some()
        })
    };
    assert!(!marked(cx));
    cx.update_window(h.into(), |_, w, cx| {
        w.render_frame(cx);
        w.input("五次吧", cx);
        let (from, _) = quote_points(&page, w, cx);
        let beside = point(from.x, from.y + px(60.));
        w.pointer_down(beside, MouseButton::Left, cx);
        w.pointer_up(beside, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(marked(cx));
}
