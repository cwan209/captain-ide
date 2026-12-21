//! Headless UI tests of the plan tab: real pointer and key events through GPUI's test platform,
//! on a fake store that records the calls.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, MouseButton, TestAppContext, WindowHandle, base::Root, point,
    px, size,
};

use super::data::fixtures::node;
use super::data::{Field, Plan, PlanData, PlanDoc, ReviewAsk, Section};
use super::page::PlanPage;
use crate::app::nav;
use crate::store::model::Data;
use crate::store::{FakeCall, Store};

const MD: &str = "# 登录改版\n\n## Plan\n\n先做后端，重试三次再报错\n\n## Tasks\n\n### 1 后端\n";

pub(super) fn plan() -> PlanData {
    let mut root = node("t_0001", None, "登录改版");
    root.version = 7;
    PlanData {
        root_id: "t_0001".into(),
        nodes: vec![root, node("t_0002", Some("t_0001"), "后端")],
        doc: Some(PlanDoc {
            plan: Some(Plan {
                prose: "先做后端，重试三次再报错".into(),
                version: 1,
            }),
            markdown: MD.into(),
            sections: vec![
                Section {
                    task_id: "t_0001".into(),
                    field: Field::Title,
                    line: 0,
                    col: 2,
                },
                Section {
                    task_id: "t_0001".into(),
                    field: Field::PlanProse,
                    line: 4,
                    col: 0,
                },
                Section {
                    task_id: "t_0002".into(),
                    field: Field::Title,
                    line: 8,
                    col: 6,
                },
            ],
        }),
        reviews: vec![ReviewAsk {
            id: "a_0001".into(),
            task_id: Some("t_0001".into()),
            kind: "plan_review".into(),
            author: "captain".into(),
            body: "请审核\nSend it back to Captain".into(),
            ..ReviewAsk::default()
        }],
        loaded: true,
        ..PlanData::default()
    }
}

pub(super) fn open(
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| Store::fake(Data::default()), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(1200.), px(800.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new("t_0001", window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    let page = page.expect("the window ran its builder");
    // The fake store's `{}` answers are refused by the snapshot check; feed the page directly.
    cx.update(|cx| page.update(cx, |p, cx| p.show(plan(), cx)));
    cx.run_until_parked();
    (handle, page, shell.store)
}

pub(super) fn calls(cx: &mut TestAppContext, store: &Entity<Store>, method: &str) -> Vec<FakeCall> {
    cx.update(|cx| store.read(cx).fake_calls())
        .into_iter()
        .filter(|c| c.method == method)
        .collect()
}

#[gpui_kit::test]
fn the_page_reads_its_tree_and_the_bar_approves_it(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    let reads: Vec<String> = cx
        .update(|cx| store.read(cx).fake_calls())
        .into_iter()
        .map(|c| c.method)
        .collect();
    for m in [
        "task.tree",
        "plan.get",
        "comment.list",
        "ask.list",
        "run.list",
    ] {
        assert!(reads.iter().any(|r| r == m), "{m} read: {reads:?}");
    }
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window
            .find("plan-bar")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(bar.starts_with("计划等你批准 · 1 个子任务"), "{bar}");
        window.click("plan-approve", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let approve = calls(cx, &store, "plan.approve");
    assert_eq!(approve.len(), 1);
    assert_eq!(approve[0].params["expectVersion"], 7);
}

#[gpui_kit::test]
fn selecting_words_and_commenting_sends_the_quote(cx: &mut TestAppContext) {
    let (handle, page, store) = open(cx);
    let at = MD.find("重试三次").unwrap();
    let quote = at..at + "重试三次".len();
    // The page reads "## Plan" as "## 计划": the pointer goes where the words are on the page.
    let on_page = super::labels::shown(MD).range_to_shown(&quote);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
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
        window.click("plan-draft", cx);
        window.input("五次吧", cx);
        window.click("plan-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    let p = &add[0].params;
    assert_eq!(
        (
            p["taskId"].as_str(),
            p["field"].as_str(),
            p["quote"].as_str(),
            p["body"].as_str()
        ),
        (
            Some("t_0001"),
            Some("plan_prose"),
            Some("重试三次"),
            Some("五次吧")
        )
    );
    assert_eq!(p["prefix"], "先做后端，");
}

#[gpui_kit::test]
fn commenting_with_nothing_selected_says_what_to_do(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-draft", cx);
        window.input("x", cx);
        window.click("plan-submit", cx);
        window.render_frame(cx);
        let notice = window
            .find("plan-notice")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(notice.starts_with("先在计划正文里选中"), "{notice}");
    })
    .unwrap();
    assert!(calls(cx, &store, "comment.add").is_empty());
}

#[gpui_kit::test]
fn send_back_needs_a_note_and_goes_to_captain(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-send-back", cx);
        window.input("先补回滚方案", cx);
        window.click("plan-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let answer = calls(cx, &store, "ask.answer");
    assert_eq!(answer.len(), 1);
    assert_eq!(answer[0].params["text"], "先补回滚方案");
    assert_eq!(answer[0].params["id"], "a_0001");
}

#[gpui_kit::test]
fn cmd_enter_approves(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-doc", cx);
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-enter"
            } else {
                "ctrl-enter"
            },
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "plan.approve").len(), 1);
}

#[gpui_kit::test]
fn cmd_enter_approves_right_after_sending_a_comment(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-draft", cx);
        window.input("五次吧", cx);
        window.click("plan-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-enter"
            } else {
                "ctrl-enter"
            },
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "plan.approve").len(), 1);
}

#[gpui_kit::test]
fn a_long_plan_wraps_and_keeps_the_column_in_the_window(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    let long = "先做后端，重试三次再报错。".repeat(40);
    if let Some(p) = d.doc.as_mut().and_then(|x| x.plan.as_mut()) {
        p.prose.clone_from(&long);
    }
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = MD.replace("先做后端，重试三次再报错", &long);
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let column = window.find("plan-submit").bounds();
        let send_back = window.find("plan-send-back").bounds();
        let width = window.viewport_size().width;
        assert!(column.right() <= width, "column {column:?} past {width:?}");
        assert!(
            send_back.right() <= width,
            "send back {send_back:?} past {width:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn angle_brackets_in_task_text_show_as_written(cx: &mut TestAppContext) {
    let (_, page, _) = open(cx);
    let mut d = plan();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = "用 `<name>` 或 <name> 命名\n".into();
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
    assert_eq!(shown.trim_end(), "用 <name> 或 <name> 命名");
}

#[gpui_kit::test]
fn a_long_review_note_wraps_and_keeps_the_buttons_on_screen(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    d.reviews[0].body = format!(
        "请审核\nSend it back to Captain\n---\n{}",
        "请看看这里的拆分。".repeat(60)
    );
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let width = window.viewport_size().width;
        for id in ["plan-approve", "plan-send-back"] {
            let b = window.find(id).bounds();
            assert!(b.right() <= width, "{id} {b:?} past {width:?}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_headings_plan_get_writes_read_in_chinese(cx: &mut TestAppContext) {
    let (_, page, _) = open(cx);
    cx.run_until_parked();
    let shown = cx.update(|cx| {
        page.read(cx)
            .text()
            .read(cx)
            .rendered_text()
            .as_str()
            .to_owned()
    });
    assert!(shown.contains("计划") && shown.contains("任务"), "{shown}");
    assert!(
        !shown.contains("Plan") && !shown.contains("Tasks"),
        "{shown}"
    );
}

#[gpui_kit::test]
fn send_back_opens_its_box_in_the_bar(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-send-back", cx);
        window.render_frame(cx);
        let bar = window.find("plan-bar").bounds();
        let draft = window.find("plan-draft").bounds();
        assert!(
            bar.contains(&draft.center()),
            "the box is in the bar: {bar:?} {draft:?}"
        );
        window.click("plan-cancel", cx);
        window.render_frame(cx);
        let bar = window.find("plan-bar").bounds();
        let draft = window.find("plan-draft").bounds();
        assert!(!bar.contains(&draft.center()), "cancel puts it back");
    })
    .unwrap();
    assert!(calls(cx, &store, "ask.answer").is_empty());
}

#[gpui_kit::test]
fn task_text_keeps_its_stars_while_the_prose_is_markdown(cx: &mut TestAppContext) {
    let (_, page, _) = open(cx);
    let mut d = plan();
    d.nodes[1].title = "**后端** 先做".into();
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = MD.replace("### 1 后端", "### 1 **后端** 先做");
        if let Some(p) = doc.plan.as_mut() {
            p.prose = "先做后端，**重试**三次再报错".into();
        }
        doc.markdown = doc.markdown.replace("先做后端，重试", "先做后端，**重试**");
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
    assert!(shown.contains("**后端** 先做"), "{shown}");
    assert!(shown.contains("先做后端，重试三次"), "{shown}");
}

#[gpui_kit::test]
fn enter_in_the_box_sends(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-send-back", cx);
        window.input("先补回滚方案", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let answer = calls(cx, &store, "ask.answer");
    assert_eq!(answer.len(), 1, "#658: Enter sends like 发送");
    assert_eq!(answer[0].params["text"], "先补回滚方案");
}

/// #658: with a dozen comments the box sat under them, far below the window.
#[gpui_kit::test]
fn the_comment_box_stays_in_the_window_under_many_comments(cx: &mut TestAppContext) {
    use super::data::{Comment, Thread};
    let (handle, page, _) = open(cx);
    let mut d = plan();
    d.threads = (0..15)
        .map(|i| Thread {
            id: format!("th_{i}"),
            task_id: "t_0001".into(),
            field: Field::PlanProse,
            quote: "重试三次".into(),
            anchor: None,
            label: None,
            state: "open".into(),
            comments: vec![Comment {
                id: format!("c_{i}"),
                author: "user".into(),
                body: "五次吧，另外失败时要写日志，方便以后查".into(),
            }],
        })
        .collect();
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        page.update(cx, |p, cx| {
            p.start(super::comments::Draft::Comment, window, cx);
        });
        window.render_frame(cx);
        let draft = window.find("plan-draft").bounds();
        let send = window.find("plan-submit").bounds();
        let height = window.viewport_size().height;
        assert!(draft.bottom() <= height, "box {draft:?} below {height:?}");
        assert!(send.bottom() <= height, "发送 {send:?} below {height:?}");
    })
    .unwrap();
}
