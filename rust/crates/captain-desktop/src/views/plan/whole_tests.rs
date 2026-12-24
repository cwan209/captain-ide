//! Luke 12/24: "I have no place to comment on the whole plan, I can only highlight something".
#![allow(clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

use super::parts_view_tests::open_demo;
use crate::demo::plan;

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
        run(cx, &|w, cx| w.click("plan-comment-whole", cx));
        run(cx, &|w, cx| {
            assert_eq!(w.find("plan-pop-quote").label(), Some("整份计划"));
            w.input("分成几层再给我看", cx);
        });
        run(cx, &|w, cx| w.click("plan-pop-send", cx));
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
        // It shows in the list, first of all, and with no room beside the text the list opens over it.
        let id = page.read_with(cx, |p, _| p.data.threads.last().unwrap().id.clone());
        if width < 1000. {
            run(cx, &|w, cx| w.click("plan-list-open", cx));
        }
        page.read_with(cx, |p, _| assert_eq!(p.talk[0].id, id));
        run(cx, &|w, _| {
            let card = w.find(gpui_kit::SharedString::from(format!("plan-card-{id}")));
            assert_eq!(card.label(), Some("整份计划：分成几层再给我看"));
        });
    }
}
