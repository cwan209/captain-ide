//! The mockup on the plan page: a card, a page shown large, an option picked by its look, a comment
//! on a page. What the page itself shows needs a Mac.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root};
use serde_json::json;

use super::mockup::{Mockup, Page, Spot};
use super::page::PlanPage;
use super::page_tests::calls;
use super::parts::Alternative;
use super::parts_view_tests::open_demo;
use crate::store::Store;

fn page(title: &str, at: &str) -> Page {
    Page {
        title: title.into(),
        at: at.into(),
    }
}

/// The demo's plan with a mockup that shows both options of its second decision.
fn with_mockup(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    let (h, view, store) = open_demo(1200., 3600., cx);
    view.update(cx, |p, cx| {
        let mut d = p.data.clone();
        let plan = d.doc.as_mut().unwrap().plan.as_mut().unwrap();
        plan.mockup = Some(Mockup {
            hash: Some("a".repeat(64)),
            pages: vec![page("首页 A", "#home-a"), page("首页 B", "#home-b")],
            without: None,
        });
        let two = &mut plan.parts.as_mut().unwrap().decisions[1];
        two.page = Some("#home-a".into());
        let other = two.alternative.take().unwrap();
        two.alternatives = vec![Alternative {
            choice: other,
            page: Some("#home-b".into()),
            ..Alternative::default()
        }];
        p.show(d, cx);
    });
    cx.run_until_parked();
    (h, view, store)
}

fn click(h: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn there(h: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) -> bool {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_page_opens_large_and_its_look_can_be_picked(cx: &mut TestAppContext) {
    let (h, _, store) = with_mockup(cx);
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        let top = |id: &'static str| window.find(id).bounds().top();
        assert!(top("plan-goal") < top("plan-mockup") && top("plan-mockup") < top("plan-today"));
    })
    .unwrap();
    click(h, "plan-mockup-1", cx);
    let asked = calls(cx, &store, "plan.mockupFile");
    assert_eq!(asked[0].params["hash"], "a".repeat(64));
    assert!(there(h, "plan-mockup-large", cx) && !there(h, "plan-doc", cx));

    click(h, "plan-mockup-back", cx);
    assert!(there(h, "plan-doc", cx) && !there(h, "plan-mockup-large", cx));
    click(h, "plan-see-1-1", cx);
    assert!(there(h, "plan-mockup-large", cx));

    // Last: after it the page reads the demo's plan again, which has no mockup.
    click(h, "plan-mockup-pick", cx);
    let sent = calls(cx, &store, "comment.add");
    let said = sent[0].params["body"].as_str().unwrap();
    assert!(said.starts_with("改用"), "{said}");
}

#[gpui_kit::test]
fn a_comment_goes_to_the_page_on_show(cx: &mut TestAppContext) {
    let (h, view, store) = with_mockup(cx);
    click(h, "plan-mockup-0", cx);
    click(h, "plan-mockup-comment", cx);
    cx.update_window(h.into(), |_, window, cx| {
        view.update(cx, |p, cx| {
            p.note
                .update(cx, |s, cx| s.set_value("安静一点", window, cx));
            p.send_note(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    let sent = calls(cx, &store, "comment.add");
    let p = &sent[0].params;
    assert_eq!(p["field"], "mockup");
    let spot = json!({"page": "#home-a", "hash": "a".repeat(64), "width": 1280});
    assert_eq!(p["spot"], spot);
}

#[test]
fn a_comment_on_a_page_reads_as_one() {
    let mut d = super::page_tests::plan();
    let spot = Spot {
        page: "#home".into(),
        ..Spot::default()
    };
    let doc = d.doc.as_mut().unwrap().plan.as_mut().unwrap();
    doc.mockup = Some(Mockup {
        hash: Some("a".into()),
        pages: vec![page("首页", "#home")],
        without: None,
    });
    let words = |spot: &Spot, quote: &str| super::model::on_mockup(&d, spot, quote);
    assert_eq!(words(&spot, ""), "Mockup · 首页");
    assert_eq!(words(&spot, "慢慢来"), "Mockup · 首页 · 慢慢来");
}
