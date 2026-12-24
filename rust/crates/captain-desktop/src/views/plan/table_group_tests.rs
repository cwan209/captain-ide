//! Groups in the task table, folded and not.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

use super::data::fixtures::node;
use super::table_tests::{act, open_table};

#[gpui_kit::test]
fn a_group_folds_its_tasks_away_and_a_task_that_is_gone_to_shows(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            d.nodes.push(node("t_0004", Some("t_0003"), "登录页"));
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
    act(cx, h, |w, _| {
        assert!(w.try_find("table-row-t_0004").is_some());
        // Only a group folds.
        assert!(w.try_find("table-group-t_0002").is_none());
    });
    act(cx, h, |w, cx| w.click("table-group-t_0003", cx));
    act(cx, h, |w, _| {
        assert!(w.try_find("table-row-t_0004").is_none());
        assert!(w.try_find("table-row-t_0003").is_some());
    });
    // From the picture of what waits for what.
    cx.update(|cx| page.update(cx, |p, cx| p.go_to_task("t_0004", cx)));
    act(cx, h, |w, _| {
        assert!(w.try_find("table-row-t_0004").is_some());
    });
}
