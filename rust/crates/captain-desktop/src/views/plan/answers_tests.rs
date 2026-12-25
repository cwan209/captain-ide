//! Mac mini 12/24: the leader answered a comment and settled it, and nothing said so.
#![allow(clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root, px};

use super::answers::Answers;
use super::page::PlanPage;
use super::parts_view_tests::open_demo;
use crate::ui::draft;

const THREAD: &str = "ct_00000000000000000000000000000001";

/// The first comment's answer comes in at `at`, and settles it.
pub(super) fn answered(page: &Entity<PlanPage>, at: &str, cx: &mut TestAppContext) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            let t = d.threads.iter_mut().find(|t| t.id == THREAD).unwrap();
            t.state = "resolved".into();
            t.comments.push(super::data::Comment {
                id: "c_answer".into(),
                author: "captain".into(),
                body: "几百条没有影响。".repeat(40),
                created_at: at.into(),
            });
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
}

/// (what the head of the comments says, how tall the thread's card is, if it is there)
fn seen(handle: WindowHandle<Root>, cx: &mut TestAppContext) -> (String, Option<gpui_kit::Pixels>) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let head = window
            .find("plan-comments-count")
            .label()
            .unwrap()
            .to_owned();
        let card = window.try_find(format!("plan-card-{THREAD}"));
        (head, card.map(|c| c.bounds().size.height))
    })
    .unwrap()
}

fn click(handle: WindowHandle<Root>, id: String, cx: &mut TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_settled_answer_shows_whole_until_it_is_read(cx: &mut TestAppContext) {
    for by in ["plan-answer-read", "plan-card"] {
        let (handle, page, _) = open_demo(2000., 2400., cx);
        cx.update(|cx| cx.set_global(Answers::default()));
        answered(&page, "2026-12-24T04:00:00.000Z", cx);
        let (head, tall) = seen(handle, cx);
        assert!(head.contains("1 条新回答"), "{head}");
        assert!(tall.unwrap() > px(200.), "the whole answer: {tall:?}");

        click(handle, format!("{by}-{THREAD}"), cx);
        let opened = page.read_with(cx, |p, _| p.thread.is_some());
        assert_eq!(opened, by == "plan-card", "the button opens nothing");
        let (head, card) = seen(handle, cx);
        assert!(!head.contains("新回答"), "{head}");
        // Read here it folds away with the settled ones; opened, it stays while it is read.
        assert_eq!(card.is_some(), opened);
        if opened {
            click(handle, format!("plan-card-head-{THREAD}"), cx);
        }
        assert_eq!(seen(handle, cx).1, None);
        click(handle, "plan-settled".into(), cx);
        let short = seen(handle, cx).1.unwrap();
        assert!(
            short < px(150.),
            "asked, and three lines of answer: {short:?}"
        );
    }
}

/// The arrows lead to it too, and on from it once it is read.
#[gpui_kit::test]
fn the_arrows_go_to_a_new_answer(cx: &mut TestAppContext) {
    let (handle, page, _) = open_demo(2000., 2400., cx);
    cx.update(|cx| cx.set_global(Answers::default()));
    answered(&page, "2026-12-24T04:00:00.000Z", cx);
    click(handle, "plan-prev-comment".into(), cx);
    page.read_with(cx, |p, _| {
        assert_eq!(p.last_thread.as_deref(), Some(THREAD));
        assert!(p.talk.iter().all(|c| !c.new_answer));
    });
}

/// Answers from before the app kept this are not all new at once, and a restart forgets nothing.
#[gpui_kit::test]
fn what_was_read_stays_read(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let (handle, page, _) = open_demo(2000., 2400., cx);
    let restart = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            if cx.has_global::<Answers>() {
                cx.remove_global::<Answers>();
            }
            draft::install(home.path(), cx);
        });
    };
    let new = |cx: &mut TestAppContext| {
        page.read_with(cx, |p, _| p.talk.iter().filter(|c| c.new_answer).count())
    };
    restart(cx);
    answered(&page, "2020-01-01T00:00:00.000Z", cx);
    assert_eq!(new(cx), 0);
    answered(&page, "2999-01-01T00:00:00.000Z", cx);
    assert_eq!(new(cx), 1);
    click(handle, format!("plan-answer-read-{THREAD}"), cx);
    assert_eq!(new(cx), 0);
    restart(cx);
    cx.update(|cx| page.update(cx, PlanPage::landed));
    assert_eq!(new(cx), 0);
}

/// The bar names the latest first, whatever its place in the plan.
#[gpui_kit::test]
fn the_latest_answer_comes_first(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(2000., 2400., cx);
    cx.update(|cx| cx.set_global(Answers::default()));
    answered(&page, "2026-12-24T04:00:00.000Z", cx);
    let (first, second) = cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            let mut later = d.threads.iter().find(|t| t.id == THREAD).unwrap().clone();
            later.id = "th_later".into();
            for c in &mut later.comments {
                c.id.push_str("_later");
            }
            later.comments.last_mut().unwrap().created_at = "2026-12-24T05:00:00.000Z".into();
            d.threads.push(later);
            p.show(d, cx);
            let ids: Vec<String> = p.newest_answers().iter().map(|c| c.id.clone()).collect();
            (ids[0].clone(), ids[1].clone())
        })
    });
    assert_eq!((first.as_str(), second.as_str()), ("th_later", THREAD));
}
