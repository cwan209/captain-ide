//! A ```` ```mermaid ```` block in the plan's prose draws as a diagram, and comments on the words
//! around it still send the right quote.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, MouseButton, TestAppContext, point, px};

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
    let shown = cx.update(|cx| {
        page.read(cx)
            .text()
            .read(cx)
            .rendered_text()
            .as_str()
            .to_owned()
    });
    // The page's text keeps the diagram's source, so offsets after it do not move.
    assert!(shown.contains("a[后端] --> b[前端]\n"), "{shown}");
    let at = md.find("重试三次").unwrap();
    let on_page = super::labels::shown(&md).range_to_shown(&(at..at + "重试三次".len()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // Drawn, not shown as code: the code's lines are not text on the page.
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(!texts.iter().any(|t| t.text().contains("-->")), "{texts:?}");
        let text = page.read(cx).doc.clone();
        let caret = |offset, affinity| {
            text.read(cx)
                .bounds_for_source_offset(offset, affinity)
                .expect("the plan was painted")
        };
        let from = caret(on_page.start, CaretAffinity::Downstream);
        let to = caret(on_page.end, CaretAffinity::Upstream);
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
fn a_block_that_does_not_parse_stays_code(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = doc.markdown.replace(
            "先做后端",
            "```mermaid\nsequenceDiagram\nA->>B: hi\n```\n\n先做后端",
        );
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(
            texts.iter().any(|t| t.text().contains("A->>B: hi")),
            "{texts:?}"
        );
    })
    .unwrap();
}
