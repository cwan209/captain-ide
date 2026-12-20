// Headless tests of the diagram through GPUI's test platform: real pointer and key events.
use gpui_kit::{
    Entity, ScrollDelta, TestAppContext, WindowHandle,
    base::Root,
    point, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};

use super::*;
use crate::views::tree::model::tests::data;

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<TreeView>) {
    cx.update(gpui_kit::init);
    let mut view = None;
    let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
        let v = cx.new(|cx| TreeView::new(data(), Some("t_1".into()), Metrics::full(), cx));
        view = Some(v.clone());
        Root::new(v, window, cx)
    });
    cx.run_until_parked();
    // The first paint measures the area; the second draws with it.
    cx.update_window(window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.render_frame(cx);
    })
    .unwrap();
    (window, view.unwrap())
}

#[gpui_kit::test]
fn boxes_are_drawn_with_their_status_and_click_selects(cx: &mut TestAppContext) {
    let (h, view) = open(cx);
    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&events);
    cx.update(|cx| {
        cx.subscribe(&view, move |_, e: &TreeEvent, _| {
            seen.borrow_mut().push(e.clone());
        })
        .detach();
    });
    cx.update_window(h.into(), |_, w, cx| {
        assert!(w.find("node-t_1").visible());
        assert!(w.find_by_label("退避 完成").visible());
        let parent = w.find("node-t_1").bounds();
        assert!(w.find("node-t_3").bounds().top() > parent.bottom());
        w.click("node-t_3", cx);
        w.render_frame(cx);
        w.double_click("node-t_2", cx);
    })
    .unwrap();
    cx.update(|cx| assert_eq!(view.read(cx).selected(), Some("t_2")));
    assert!(events.borrow().contains(&TreeEvent::Selected("t_3".into())));
    assert!(events.borrow().contains(&TreeEvent::Open("t_2".into())));
}

#[gpui_kit::test]
fn keys_move_zoom_and_switch_to_the_list(cx: &mut TestAppContext) {
    let (h, view) = open(cx);
    cx.update_window(h.into(), |_, w, cx| {
        w.click("node-t_1", cx);
        w.press("down", cx);
        w.press("right", cx);
    })
    .unwrap();
    cx.update(|cx| assert_eq!(view.read(cx).selected(), Some("t_3")));
    let before = cx.update(|cx| view.read(cx).viewport().scale);
    cx.update_window(h.into(), |_, w, cx| {
        w.press("-", cx);
        w.press("v", cx);
        w.render_frame(cx);
        assert!(w.find("row-t_3").visible());
        assert!(w.try_find("node-t_3").is_none());
    })
    .unwrap();
    cx.update(|cx| {
        assert!(view.read(cx).viewport().scale < before);
        assert!(view.read(cx).is_list());
    });
}

#[gpui_kit::test]
fn the_wheel_pans_without_zooming(cx: &mut TestAppContext) {
    let (h, view) = open(cx);
    let before = cx.update(|cx| view.read(cx).viewport());
    cx.update_window(h.into(), |_, w, cx| {
        w.scroll(
            "tree-canvas",
            ScrollDelta::Pixels(point(px(40.), px(30.))),
            cx,
        );
    })
    .unwrap();
    let panned = cx.update(|cx| view.read(cx).viewport());
    assert!(
        panned.origin.0 < before.origin.0,
        "{before:?} -> {panned:?}"
    );
    assert!((panned.scale - before.scale).abs() < f32::EPSILON);
}
