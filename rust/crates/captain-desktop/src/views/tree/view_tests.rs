// Headless tests of the diagram through GPUI's test platform: real pointer and key events.
use gpui_kit::{
    Entity, TestAppContext, WindowHandle,
    base::Root,
    px, size,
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
