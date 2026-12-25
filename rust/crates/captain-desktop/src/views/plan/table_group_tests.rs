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

#[gpui_kit::test]
fn a_group_inside_a_part_starts_folded_and_names_its_tasks(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            d.nodes.push(node("t_0004", Some("t_0003"), "日历排课"));
            d.nodes.push(node("t_0005", Some("t_0004"), "排课规则"));
            d.nodes.push(node("t_0006", Some("t_0004"), "日历显示"));
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
    act(cx, h, |w, _| {
        assert!(w.try_find("table-row-t_0004").is_some());
        assert!(w.try_find("table-inside-t_0004").is_some());
        assert!(w.try_find("table-row-t_0005").is_none());
    });
    act(cx, h, |w, cx| w.click("table-group-t_0004", cx));
    act(cx, h, |w, _| {
        assert!(w.try_find("table-inside-t_0004").is_none());
        let group = w.find("table-row-t_0004").bounds();
        let task = w.find("table-row-t_0005").bounds();
        let frame = w.find("table-frame-t_0004").bounds();
        assert!(task.left() > group.left() + gpui_kit::px(20.));
        assert!(frame.contains(&task.origin) && frame.contains(&group.origin));
    });
    // From the contents or the picture.
    act(cx, h, |w, cx| w.click("table-group-t_0004", cx));
    cx.update(|cx| page.update(cx, |p, cx| p.go_to_task("t_0006", cx)));
    act(cx, h, |w, _| {
        assert!(w.try_find("table-row-t_0006").is_some());
    });
}

#[gpui_kit::test]
fn every_level_opens_the_same_way_and_keeps_room_for_its_words(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    let ids = [
        "t_0003", "t_0004", "t_0005", "t_0006", "t_0007", "t_0008", "t_0009",
    ];
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            for pair in ids.windows(2) {
                d.nodes.push(node(pair[1], Some(pair[0]), "再下一层"));
            }
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
    for id in &ids[1..6] {
        let group = format!("table-group-{id}");
        act(cx, h, |w, cx| {
            w.click(gpui_kit::SharedString::from(group), cx);
        });
    }
    act(cx, h, |w, _| {
        let left = |id: &str| {
            let row = gpui_kit::SharedString::from(format!("table-row-{id}"));
            w.find(row).bounds().left()
        };
        for pair in ids.windows(2) {
            assert!(left(pair[1]) > left(pair[0]));
        }
        assert!(left(ids[6]) - left(ids[0]) < gpui_kit::px(140.));
    });
}
