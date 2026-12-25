//! A long plan: going to a comment brings its words on screen (L23), and only what is on screen is
//! laid out (L24, exploratory test 12/22: 700 sections, 200 comments).
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fmt::Write as _;

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root, px};

use super::data::{Anchor, Comment, Field, PlanData, Thread};
use super::page::PlanPage;
use super::page_tests::{open, plan};

/// `n` sections, and a comment on the marked words of each of `on`.
fn long(n: usize, on: &[usize]) -> PlanData {
    let mut prose = String::new();
    for i in 0..n {
        let _ = write!(
            prose,
            "### 第 {i} 节\n\n先看现状，再改「字段{i}号」，最后补测试。\n\n- 一条\n- 两条\n\n"
        );
    }
    let prose = prose.trim_end().to_owned();
    let mut d = plan();
    d.threads = on
        .iter()
        .map(|i| {
            let quote = format!("字段{i}号");
            let at = prose.find(&quote).unwrap();
            let start = prose[..at].encode_utf16().count();
            Thread {
                spot: None,
                id: format!("th_{i}"),
                task_id: "t_0001".into(),
                field: Field::PlanProse,
                anchor: Some(Anchor {
                    start,
                    end: start + quote.encode_utf16().count(),
                }),
                quote,
                label: None,
                state: "open".into(),
                comments: vec![Comment {
                    id: format!("c_{i}"),
                    author: "user".into(),
                    body: "再想想".into(),
                    ..Comment::default()
                }],
            }
        })
        .collect();
    let doc = d.doc.as_mut().unwrap();
    doc.markdown = doc.markdown.replace("先做后端，重试三次再报错", &prose);
    doc.sections[2].line += prose.lines().count() - 1;
    doc.plan.as_mut().unwrap().prose = prose;
    d
}

/// Whether section `i`'s marked words are inside the text's area.
fn on_screen(
    handle: WindowHandle<Root>,
    page: &Entity<PlanPage>,
    i: usize,
    cx: &mut TestAppContext,
) -> bool {
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        // Scrolling to a piece, then to its line, takes a frame each.
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let area = window.find("plan-doc").bounds();
        let p = page.read(cx);
        let md = &p.data.doc.as_ref().unwrap().markdown;
        let at = md.find(&format!("字段{i}号")).unwrap();
        p.doc
            .bounds_at(at, CaretAffinity::Downstream, cx)
            .is_some_and(|b| b.top() >= area.top() && b.bottom() <= area.bottom())
    })
    .unwrap()
}

fn click(handle: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_comments_card_brings_its_words_on_screen(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    cx.update(|cx| page.update(cx, |p, cx| p.show(long(80, &[3, 40, 79]), cx)));
    assert!(!on_screen(handle, &page, 40, cx));
    click(handle, "plan-card-th_40", cx);
    assert!(on_screen(handle, &page, 40, cx));
    click(handle, "plan-card-th_3", cx);
    assert!(on_screen(handle, &page, 3, cx), "and back up");
}

#[gpui_kit::test]
fn next_and_previous_go_through_the_open_comments(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    cx.update(|cx| page.update(cx, |p, cx| p.show(long(80, &[3, 40, 79]), cx)));
    for (button, section) in [
        ("plan-next-comment", 3),
        ("plan-next-comment", 40),
        ("plan-next-comment", 79),
        ("plan-next-comment", 3),
        ("plan-prev-comment", 79),
    ] {
        click(handle, button, cx);
        assert!(on_screen(handle, &page, section, cx), "{button}: {section}");
    }
}

#[gpui_kit::test]
fn only_what_is_near_the_screen_is_laid_out(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    cx.update(|cx| page.update(cx, |p, cx| p.show(long(700, &[699]), cx)));
    let painted = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            gpui_kit::base::test_support::texts(window).len()
        })
        .unwrap()
    };
    let at_top = painted(cx);
    assert!(at_top < 200, "{at_top} texts for one screen");
    click(handle, "plan-card-th_699", cx);
    assert!(on_screen(handle, &page, 699, cx));
    let at_end = painted(cx);
    assert!(at_end < 200, "{at_end} texts for one screen");
}

/// The page is read again on every change of the tree: that must not move the person.
#[gpui_kit::test]
fn an_edit_elsewhere_keeps_the_place(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let d = long(80, &[40]);
    cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
    click(handle, "plan-card-th_40", cx);
    assert!(on_screen(handle, &page, 40, cx));
    let mut d = d;
    let doc = d.doc.as_mut().unwrap();
    doc.markdown = doc.markdown.replacen("先看现状", "先弄清现状", 1);
    let prose = &mut doc.plan.as_mut().unwrap().prose;
    *prose = prose.replacen("先看现状", "先弄清现状", 1);
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    assert!(on_screen(handle, &page, 40, cx));
}

/// Mac mini 12/23: a page wider than the comment column opened at its end, every time. It was drawn
/// before anything was read, and what came in went above where it stood.
#[gpui_kit::test]
fn a_plan_opens_at_its_start(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let draw = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    };
    let top = |cx: &mut TestAppContext| cx.update(|cx| page.read(cx).doc.list.logical_scroll_top());
    cx.update(|cx| {
        page.update(cx, |p, _| {
            p.doc.set_rows(Vec::new(), &[]);
            p.shown.clear();
        });
    });
    draw(cx);
    cx.update(|cx| page.update(cx, |p, cx| p.show(long(80, &[]), cx)));
    draw(cx);
    assert_eq!((top(cx).item_ix, top(cx).offset_in_item), (0, px(0.)));
}

/// The text is the same before and after; an app that stayed open kept saying the plan was missing
/// where one opened later did not (exploratory test 12/23).
#[gpui_kit::test]
fn a_draft_that_is_started_drops_its_empty_plan(cx: &mut TestAppContext) {
    let (_, page, _) = open(cx);
    let mut d = plan();
    d.nodes.truncate(1);
    d.nodes[0].phase = "draft".into();
    let doc = d.doc.as_mut().unwrap();
    doc.markdown = "# 导出\n\n改一个按钮\n\n## Plan\n\n_No plan prose yet._\n".into();
    doc.sections.clear();
    doc.plan.as_mut().unwrap().prose = String::new();
    let shown = |d: &PlanData, cx: &mut TestAppContext| {
        cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
        cx.update(|cx| page.read(cx).doc.texts().join("\n"))
    };
    assert!(shown(&d, cx).contains("还没有计划说明"));
    d.nodes[0].phase = "approved".into();
    let after = shown(&d, cx);
    assert!(after.contains("改一个按钮"), "{after}");
    assert!(!after.contains("还没有计划说明"), "{after}");
}
