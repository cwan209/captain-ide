//! The mockup on the plan page: a card, a page shown large, an option picked by its look, a comment
//! on a page. What the page itself shows needs a Mac.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Image, ImageFormat, TestAppContext, WindowHandle, base::Root,
};
use serde_json::{Value, json};

use super::mockup::{Mockup, Page};
use super::page::PlanPage;
use super::page_tests::calls;
use super::parts::Alternative;
use super::parts_view_tests::open_demo;
use crate::store::Store;
use crate::views::web::view::{Pick, WebView};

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

/// The spot and the quote of the comment "安静一点" on the page on show; `pick`: what was clicked in it.
fn comment(
    h: WindowHandle<Root>,
    view: &Entity<PlanPage>,
    store: &Entity<Store>,
    pick: Option<Pick>,
    cx: &mut TestAppContext,
) -> Value {
    click(h, "plan-mockup-comment", cx);
    cx.update_window(h.into(), |_, window, cx| {
        view.update(cx, |p, cx| {
            if let Some(pick) = pick {
                p.spot_clicked(&pick, window, cx);
            }
            p.note
                .update(cx, |s, cx| s.set_value("安静一点", window, cx));
            p.send_note(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    let p = calls(cx, store, "comment.add")[0].params.clone();
    assert_eq!(p["field"], "mockup");
    json!([p["spot"], p["quote"]])
}

#[gpui_kit::test]
fn a_comment_goes_to_the_page_that_a_link_led_to(cx: &mut TestAppContext) {
    let (h, view, store) = with_mockup(cx);
    click(h, "plan-mockup-0", cx);
    // A link in the first page led to one that the leader did not name.
    view.update(cx, |p, cx| {
        let web = WebView::new("/nowhere.html".into(), Rc::new(|_| true), cx);
        web.update(cx, |w, cx| w.show("#thanks", 1280, cx));
        p.page_moved(&web, cx);
    });
    let spot = json!({"page": "#thanks", "hash": "a".repeat(64), "width": 1280});
    assert_eq!(comment(h, &view, &store, None, cx), json!([spot, ""]));
}

#[gpui_kit::test]
fn a_comment_goes_to_the_spot_that_was_clicked(cx: &mut TestAppContext) {
    let (h, view, store) = with_mockup(cx);
    click(h, "plan-mockup-0", cx);
    let pick = Pick {
        at: "h1".into(),
        x: 100,
        y: 500,
        text: "慢慢来".into(),
    };
    let spot = json!({
        "page": "#home-a", "hash": "a".repeat(64), "width": 1280, "at": "h1", "x": 100, "y": 500,
    });
    let sent = comment(h, &view, &store, Some(pick), cx);
    assert_eq!(sent, json!([spot, "慢慢来"]));
}

/// The page works again as soon as nothing is being written about it.
#[gpui_kit::test]
fn a_click_picks_only_while_a_comment_is_written(cx: &mut TestAppContext) {
    let (h, view, _) = with_mockup(cx);
    click(h, "plan-mockup-0", cx);
    let web = view.update(cx, |p, cx| {
        let web = WebView::new("/nowhere.html".into(), Rc::new(|_| true), cx);
        p.show_in(web.clone(), cx);
        web
    });
    let picking = |cx: &mut TestAppContext| web.read_with(cx, |w, _| w.picking());
    assert!(!picking(cx));
    click(h, "plan-mockup-comment", cx);
    assert!(picking(cx));
    // Nothing was written, so a second press ends it.
    click(h, "plan-mockup-comment", cx);
    assert!(!picking(cx));
    click(h, "plan-mockup-comment", cx);
    click(h, "plan-mockup-back", cx);
    assert!(!picking(cx));
}

/// Before anything is opened the person sees the look; a page without a picture keeps its name.
#[gpui_kit::test]
fn the_card_shows_a_picture_of_each_page(cx: &mut TestAppContext) {
    let (h, view, _) = with_mockup(cx);
    assert!(!there(h, "plan-mockup-picture-0", cx));
    let png = include_bytes!("../../../bundle/icon.png").to_vec();
    let image = Arc::new(Image::from_bytes(ImageFormat::Png, png));
    view.update(cx, |p, cx| p.keep_picture("#home-b".into(), image, cx));
    assert!(!there(h, "plan-mockup-picture-0", cx) && there(h, "plan-mockup-picture-1", cx));

    // Another mockup has other pictures.
    view.update(cx, |p, cx| {
        let mut d = p.data.clone();
        let plan = d.doc.as_mut().unwrap().plan.as_mut().unwrap();
        plan.mockup.as_mut().unwrap().hash = Some("b".repeat(64));
        p.show(d, cx);
    });
    assert!(!there(h, "plan-mockup-picture-1", cx));
    click(h, "plan-mockup-1", cx);
    assert!(there(h, "plan-mockup-large", cx));
}
