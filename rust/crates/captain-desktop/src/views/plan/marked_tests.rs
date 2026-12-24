//! The marks at what changed in a plan, over the demo's plan.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App, AppContext as _, Entity, TestAppContext, Window, WindowHandle, base::Root};

use super::marks::{Place, Spot};
use super::page::PlanPage;
use super::parts::Parts;
use super::parts_view_tests::open_demo;

fn draw(h: WindowHandle<Root>, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
    cx.update_window(h.into(), |_, window, cx| {
        window.render_frame(cx);
        f(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The plan's words in the file and in its parts, each `(old, new)` replaced.
fn reword(page: &Entity<PlanPage>, words: &[(&str, &str)], cx: &mut TestAppContext) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let doc = p.data.doc.as_mut().unwrap();
            let plan = doc.plan.as_mut().unwrap();
            let mut parts: Parts = plan.parts.take().unwrap();
            for (old, new) in words {
                assert!(doc.markdown.contains(old), "{old}");
                doc.markdown = doc.markdown.replace(old, new);
                plan.prose = plan.prose.replace(old, new);
                parts.goal = parts.goal.replace(old, new);
                for d in &mut parts.decisions {
                    d.choice = d.choice.replace(old, new);
                    d.why = d.why.replace(old, new);
                    for a in &mut d.alternatives {
                        a.choice = a.choice.replace(old, new);
                    }
                }
                for r in &mut parts.risks {
                    r.what = r.what.replace(old, new);
                    r.consequence = r.consequence.replace(old, new);
                }
            }
            plan.parts = Some(parts);
            plan.version += 1;
            p.landed(cx);
        });
    });
    cx.run_until_parked();
}

fn spots(page: &Entity<PlanPage>, cx: &mut TestAppContext) -> Vec<Spot> {
    cx.update(|cx| page.read(cx).marks.spots().to_vec())
}

#[gpui_kit::test]
fn what_changed_is_marked_where_it_stands(cx: &mut TestAppContext) {
    let (handle, page, _) = open_demo(1200., 3600., cx);
    draw(handle, cx, |w, _| {
        assert!(w.try_find("plan-mark-decision-0").is_none());
    });
    let new = [(
        "一眼能看出哪些会重发，漏了的默认不重试。",
        "漏了的默认不重试。",
    )];
    reword(&page, &new, cx);
    let want = Spot {
        place: Place::Decision(1),
        new: false,
        was: vec!["一眼能看出哪些会重发，漏了的默认不重试。".into()],
    };
    assert_eq!(spots(&page, cx), [want]);
    draw(handle, cx, |w, cx| {
        assert_eq!(
            w.find("plan-mark-decision-1").label(),
            Some("改过 · 看原来的")
        );
        assert!(w.try_find("plan-mark-decision-0").is_none());
        assert!(w.try_find("plan-mark-decision-1-was").is_none());
        w.click("plan-mark-decision-1", cx);
    });
    draw(handle, cx, |w, _| {
        let was = w.find("plan-mark-decision-1-was");
        assert!(was.label().unwrap().contains("一眼能看出"));
    });
    // The person goes on to write: the marks stay to be read.
    cx.update(|cx| page.update(cx, PlanPage::looked));
    draw(handle, cx, |w, _| {
        assert!(w.try_find("plan-mark-decision-1").is_some());
    });
}

#[gpui_kit::test]
fn a_decision_that_turned_says_what_it_was(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 3600., cx);
    // The two options change places.
    let swap = [
        ("放在 client 层", "〇"),
        ("每个命令自己重试", "放在 client 层"),
        ("〇", "每个命令自己重试"),
    ];
    reword(&page, &swap, cx);
    let spots = spots(&page, cx);
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0].place, Place::Decision(0));
    assert_eq!(spots[0].was, ["原来选的是「放在 client 层」"]);
}

#[gpui_kit::test]
fn a_changed_task_and_a_new_one_are_marked_in_the_table(cx: &mut TestAppContext) {
    let (handle, page, _) = open_demo(1200., 3600., cx);
    let id = cx.update(|cx| {
        page.update(cx, |p, cx| {
            let last = p.data.nodes.last_mut().unwrap();
            last.brief = "另一件事".into();
            let id = last.id.clone();
            let mut new = last.clone();
            new.id = "t_new".into();
            new.title = "新任务".into();
            p.data.nodes.push(new);
            p.landed(cx);
            id
        })
    });
    cx.run_until_parked();
    let tag: &'static str = Box::leak(format!("table-mark-{id}").into_boxed_str());
    let was: &'static str = Box::leak(format!("{tag}-was").into_boxed_str());
    draw(handle, cx, |w, cx| {
        assert_eq!(w.find("table-mark-t_new").label(), Some("新加的"));
        w.click(tag, cx);
    });
    draw(handle, cx, |w, _| {
        assert_eq!(w.find(tag).label(), Some("改过 · 收起原来的"));
        assert!(w.find(was).label().unwrap().contains("每次重试记一行日志"));
    });
}

/// A reason changed with a task, and the bar told of the task only (a real leader, 12/24).
#[gpui_kit::test]
fn words_that_changed_with_a_task_are_told_too(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 3600., cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            p.data.nodes.last_mut().unwrap().brief = "另一件事".into();
            p.landed(cx);
        });
    });
    let said = |cx: &mut TestAppContext| page.read_with(cx, |p, _| p.news_brief()).unwrap();
    assert_eq!(said(cx), "任务：改了 1 个");
    let new = [(
        "一眼能看出哪些会重发，漏了的默认不重试。",
        "漏了的默认不重试。",
    )];
    reword(&page, &new, cx);
    assert_eq!(
        said(cx),
        "任务：改了 1 个 · 计划正文的文字也改了，改的地方有标记"
    );
}

/// The things left out stand on one line, and it came once for each of them (a real leader, 12/24).
#[gpui_kit::test]
fn a_line_of_several_things_is_shown_once(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 3600., cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let doc = p.data.doc.as_mut().unwrap();
            let plan = doc.plan.as_mut().unwrap();
            let opening = plan.parts.as_mut().unwrap().opening.as_mut().unwrap();
            opening.left_out[0] = "下载文件时的重试".into();
            for text in [&mut doc.markdown, &mut plan.prose] {
                *text = text.replace("上传文件时的重试", "下载文件时的重试");
            }
            plan.version += 1;
            p.landed(cx);
        });
    });
    let spots = spots(&page, cx);
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0].was, ["这次故意不做：上传文件时的重试 ·…"]);
}

/// Nothing stands as it was: marks everywhere would say nothing.
#[gpui_kit::test]
fn another_plan_has_no_marks_on_everything(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 3600., cx);
    reword(
        &page,
        &[("重试", "再试"), ("命令", "请求"), ("断网", "掉线")],
        cx,
    );
    assert_eq!(spots(&page, cx), []);
}
