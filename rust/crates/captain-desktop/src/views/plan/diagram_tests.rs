//! A ```` ```mermaid ```` block in the plan's prose draws as a diagram, and comments on the words
//! around it still send the right quote.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, MouseButton, ScrollDelta, TestAppContext, point, px};

use super::page_tests::{calls, open, plan};

const PROSE: &str =
    "先画图：\n\n```mermaid\nflowchart LR\na[后端] --> b[前端]\n```\n\n先做后端，重试三次再报错";

fn md() -> String {
    format!("# 登录改版\n\n## Plan\n\n{PROSE}\n\n## Tasks\n\n### 1 后端\n")
}

#[gpui_kit::test]
fn a_mermaid_block_draws_and_comments_after_it_keep_their_quote(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    let md = md();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = md.clone();
        if let Some(p) = doc.plan.as_mut() {
            p.prose = PROSE.into();
        }
        // The task title moved down by the prose's extra lines.
        doc.sections[2].line = md.lines().position(|l| l == "### 1 后端").unwrap();
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    let shown = cx.update(|cx| page.read(cx).text().rendered(cx));
    // The page's text keeps the diagram's source, so offsets after it do not move.
    assert!(shown.contains("a[后端] --> b[前端]\n"), "{shown}");
    let at = md.find("重试三次").unwrap();
    let quote = at..at + "重试三次".len();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // Drawn, not shown as code: the code's lines are not text on the page.
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(!texts.iter().any(|t| t.text().contains("-->")), "{texts:?}");
        let caret = |offset, side| {
            let at = page.read(cx).doc.bounds_at(offset, side, cx);
            at.expect("the plan was painted")
        };
        let from = caret(quote.start, CaretAffinity::Downstream);
        let to = caret(quote.end, CaretAffinity::Upstream);
        let (from, to) = (
            point(from.origin.x + px(1.), from.center().y),
            point(to.origin.x - px(1.), to.center().y),
        );
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .unwrap();
    // The selection lands after a paint; the comment box opens on the next frame.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.input("五次吧", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].params["quote"], "重试三次");
    // The prefix is source text before the quote, as for any block.
    let prefix = add[0].params["prefix"].as_str().unwrap();
    assert!(prefix.ends_with("先做后端，"), "{prefix}");
}

#[gpui_kit::test]
fn a_data_model_draws_as_tables(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = doc.markdown.replace(
            "先做后端",
            "```mermaid\nerDiagram\nusers ||--o{ logins : \"\"\nusers {\n int id PK\n}\n```\n\n先做后端",
        );
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("diagram-canvas").bounds().size.height > px(50.));
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(
            !texts.iter().any(|t| t.text().contains("||--o{")),
            "{texts:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_block_that_does_not_parse_stays_code(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = doc.markdown.replace(
            "先做后端",
            "```mermaid\nstateDiagram-v2\nIdle --> Busy\n```\n\n先做后端",
        );
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(
            texts.iter().any(|t| t.text().contains("Idle --> Busy")),
            "{texts:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_wheel_scrolls_the_page_and_a_sideways_swipe_only_the_diagram(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let row: Vec<String> = (0..14)
        .map(|i| format!("a --> n{i}[第 {i} 步处理请求]"))
        .collect();
    let wide = format!("```mermaid\nflowchart TD\n{}\n```", row.join("\n"));
    let tail = "\n\n后面还有很多段落。".repeat(40);
    let mut d = plan();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = doc
            .markdown
            .replace("先做后端", &format!("{wide}\n\n先做后端"))
            .replace("## Tasks", &format!("{tail}\n\n## Tasks"));
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    let at = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let canvas = window.find("diagram-canvas").bounds();
            let text = gpui_kit::base::test_support::texts(window)
                .into_iter()
                .find(|t| t.text().starts_with("先做后端"))
                .expect("the prose after the diagram")
                .bounds();
            (canvas.left(), canvas.top(), text.top())
        })
        .unwrap()
    };
    let (x0, y0, t0) = at(cx);
    // The diagram's own box is named after where its block starts on the page.
    let start = cx.update(|cx| {
        let texts = page.read(cx).doc.texts();
        texts.iter().find_map(|t| t.find("```mermaid")).unwrap()
    });
    let outer = format!("diagram-{start}");
    let wheel = |cx: &mut TestAppContext, dx: f32, dy: f32| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.scroll(
                gpui_kit::SharedString::from(outer.clone()),
                ScrollDelta::Pixels(point(px(dx), px(dy))),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    };
    wheel(cx, 0., -120.);
    let (x1, y1, t1) = at(cx);
    assert_eq!(x1, x0, "the wheel must not slide the diagram sideways");
    assert!(y1 < y0 && t1 < t0, "the wheel scrolls the page");
    wheel(cx, -200., 0.);
    let (x2, y2, t2) = at(cx);
    assert!(x2 < x1, "a sideways swipe slides the diagram");
    assert_eq!((y2, t2), (y1, t1), "and leaves the page where it was");
}
