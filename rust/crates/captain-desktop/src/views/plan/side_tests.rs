//! Luke 12/24: "need a comments list on the right hand side".
#![allow(clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root, px, size};

use super::data::{Anchor, Comment, Field, PlanData, Thread};
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use super::popover::Pop;
use crate::store::Store;

/// A thread on `quote` in the plan's text, or on all of `task` where there is none.
fn on(id: &str, task: &str, quote: &str, state: &str, d: &PlanData) -> Thread {
    let prose = d.doc.as_ref().unwrap().prose().to_owned();
    let at = prose.find(quote).unwrap();
    let start = prose[..at].encode_utf16().count();
    let len = quote.encode_utf16().count();
    Thread {
        id: id.into(),
        task_id: task.into(),
        field: if len == 0 {
            Field::Node
        } else {
            Field::PlanProse
        },
        quote: quote.into(),
        anchor: (len > 0).then_some(Anchor {
            start,
            end: start + len,
        }),
        label: None,
        state: state.into(),
        comments: vec![Comment {
            id: format!("c_{id}"),
            author: "user".into(),
            body: "为什么？".into(),
            ..Comment::default()
        }],
    }
}

/// One on a task, one settled, one on words, one on the whole plan: made in this order.
fn shown(
    width: f32,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    d.threads = vec![
        on("th_task", "t_0002", "", "open", &d),
        on("th_done", "t_0001", "重试三次", "resolved", &d),
        on("th_words", "t_0001", "重试三次", "open", &d),
        on("th_all", "t_0001", "", "open", &d),
    ];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.simulate_window_resize(handle.into(), size(px(width), px(900.)));
    cx.run_until_parked();
    (handle, page, store)
}

/// The cards from top to bottom.
fn cards(handle: WindowHandle<Root>, cx: &mut TestAppContext) -> Vec<&'static str> {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let mut all: Vec<_> = ["th_all", "th_words", "th_task", "th_done"]
            .into_iter()
            .filter_map(|id| {
                let card = window.try_find(format!("plan-card-{id}"))?;
                Some((card.bounds().top(), id))
            })
            .collect();
        all.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        all.into_iter().map(|(_, id)| id).collect()
    })
    .unwrap()
}

fn click(handle: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn has(handle: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) -> bool {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_list_follows_the_page_with_the_whole_plan_first(cx: &mut TestAppContext) {
    let (handle, _, _) = shown(1200., cx);
    assert_eq!(cards(handle, cx), ["th_all", "th_words", "th_task"]);
    click(handle, "plan-settled", cx);
    assert_eq!(
        cards(handle, cx),
        ["th_all", "th_words", "th_task", "th_done"]
    );
}

#[gpui_kit::test]
fn a_thread_is_answered_in_its_card(cx: &mut TestAppContext) {
    let (handle, page, store) = shown(1200., cx);
    click(handle, "plan-card-th_words", cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let card = window.find("plan-card-th_words").bounds();
        let input = window.find("plan-pop-input").bounds();
        assert!(card.contains(&input.center()), "{card:?} {input:?}");
        window.input("因为网络会断", cx);
    })
    .unwrap();
    click(handle, "plan-pop-send", cx);
    let reply = calls(cx, &store, "comment.reply");
    assert_eq!(reply[0].params["threadId"], "th_words");
    assert_eq!(reply[0].params["body"], "因为网络会断");
    assert!(
        page.read_with(cx, |p, _| p.pop.is_some()),
        "open for the answer"
    );
}

/// Shut under the pointer the card above gets shorter, and the click lands on another one.
#[gpui_kit::test]
fn one_click_goes_from_a_card_to_the_next(cx: &mut TestAppContext) {
    let (handle, page, _) = shown(1200., cx);
    for id in ["plan-card-th_all", "plan-card-th_task"] {
        click(handle, id, cx);
        page.read_with(cx, |p, _| {
            let open = matches!(&p.pop, Some(Pop::Thread(t)) if id.ends_with(t.as_str()));
            assert!(open, "{id}");
        });
    }
}

#[gpui_kit::test]
fn the_list_folds_and_stays_folded_on_the_next_page(cx: &mut TestAppContext) {
    let (handle, _, _) = shown(1200., cx);
    click(handle, "plan-list-shut", cx);
    assert!(!has(handle, "plan-column", cx));
    let (next, _, _) = shown(1200., cx);
    assert!(!has(next, "plan-column", cx));
    click(next, "plan-list-open", cx);
    assert!(has(next, "plan-column", cx));
}

/// Over the text it takes no room from it.
#[gpui_kit::test]
fn a_narrow_window_opens_the_list_over_the_text(cx: &mut TestAppContext) {
    let (handle, page, _) = shown(800., cx);
    assert!(!has(handle, "plan-column", cx));
    click(handle, "plan-list-open", cx);
    assert!(has(handle, "plan-column", cx));
    let text = page.read_with(cx, |p, _| p.doc.width());
    assert!(text > px(700.), "{text:?}");
    click(handle, "plan-list-shut", cx);
    assert!(!has(handle, "plan-column", cx));
}
