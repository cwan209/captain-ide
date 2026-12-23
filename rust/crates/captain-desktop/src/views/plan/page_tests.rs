//! Headless UI tests of the plan tab: real pointer and key events through GPUI's test platform,
//! on a fake store that records the calls.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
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
                parts: None,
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
    open_at("t_0001", cx)
}

pub(super) fn open_at(
    task: &'static str,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| Store::fake(Data::default()), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(1200.), px(800.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new(task, window, cx));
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

/// It read as a plan with no tasks.
#[gpui_kit::test]
fn a_plan_not_read_yet_says_so(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find("plan-not-read").is_some()
        })
        .unwrap()
    };
    assert!(!shown(cx));
    cx.update(|cx| page.update(cx, |p, cx| p.show(PlanData::default(), cx)));
    cx.run_until_parked();
    assert!(shown(cx));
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
fn commenting_with_nothing_selected_says_what_to_do(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // On the prose at the top: the task table below has its own menu.
        window.click_with_options(
            "plan-doc",
            gpui_kit::test::ClickOptions::new()
                .with_offset(gpui_kit::point(gpui_kit::px(40.), gpui_kit::px(40.)))
                .with_button(gpui_kit::MouseButton::Right),
            cx,
        );
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("c", cx);
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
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
    let (handle, page, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-send-back", cx);
        window.render_frame(cx);
        // Not the comment box's "select text to comment" (Mac mini 12/21).
        let hint = page
            .read(cx)
            .draft
            .read(cx)
            .presentation()
            .placeholder()
            .to_string();
        assert_eq!(hint, "要改什么？");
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
        // The empty part under the plan; its middle is a cell of the table, which opens a box.
        let at = window.find("plan-doc").bounds().bottom_right() - gpui_kit::point(px(9.), px(9.));
        window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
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
fn approve_waits_while_a_plan_check_runs(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    let with_check = |ended: Option<&str>| {
        let mut d = Data::default();
        d.runs.insert(
            "r_c".into(),
            crate::store::model::Run {
                id: "r_c".into(),
                task_id: Some("t_0001".into()),
                state: "running".into(),
                role: "verifier".into(),
                purpose: Some("plan_check".into()),
                ended_at: ended.map(str::to_owned),
                ..crate::store::model::Run::default()
            },
        );
        d
    };
    cx.update(|cx| store.update(cx, |s, cx| s.set_data(with_check(None), cx)));
    cx.run_until_parked();
    let key = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window.find("plan-bar");
        assert!(
            bar.label().is_some_and(|l| l.contains("计划还在检查")),
            "{:?}",
            bar.label()
        );
        window.click("plan-approve", cx);
        window.click("plan-doc", cx);
        window.press(key, cx);
    })
    .unwrap();
    cx.run_until_parked();
    // The daemon would refuse it (#806): nothing is sent while the check runs.
    assert!(calls(cx, &store, "plan.approve").is_empty());
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            s.set_data(with_check(Some("2026-12-21T12:00:00Z")), cx);
        });
    });
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-approve", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "plan.approve").len(), 1);
}

#[gpui_kit::test]
fn only_the_mouse_approves_right_after_sending_a_comment(cx: &mut TestAppContext) {
    let (handle, _, store) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click("table-row-t_0002", cx);
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("c", cx);
    })
    .unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.input("五次吧", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(calls(cx, &store, "comment.add").len(), 1);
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
    // On purpose since 12/22 (#591 let it): a second ⌘↵ started the plan just commented on.
    assert_eq!(calls(cx, &store, "plan.approve").len(), 0);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-approve", cx);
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
        let column = window.find("plan-column").bounds();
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
    let shown = cx.update(|cx| page.read(cx).text().rendered(cx));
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
    let shown = cx.update(|cx| page.read(cx).text().rendered(cx));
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
        assert!(window.try_find("plan-draft").is_none(), "cancel closes it");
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
    let shown = cx.update(|cx| page.read(cx).text().rendered(cx));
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
                ..Comment::default()
            }],
        })
        .collect();
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        page.update(cx, |p, cx| {
            p.start(super::comments::Draft::Node("t_0002".into()), window, cx);
        });
        window.render_frame(cx);
        let draft = window.find("plan-pop-input").bounds();
        let send = window.find("plan-pop-send").bounds();
        let height = window.viewport_size().height;
        assert!(draft.bottom() <= height, "box {draft:?} below {height:?}");
        assert!(send.bottom() <= height, "发送 {send:?} below {height:?}");
    })
    .unwrap();
}

/// A plan could be approved without its open questions showing anywhere on the page (Luke 12/22).
#[gpui_kit::test]
fn the_plan_shows_its_open_questions_and_a_click_answers(cx: &mut TestAppContext) {
    use crate::store::model::{Ask, Node, Run};
    cx.update(gpui_kit::init);
    let question = |id: &str, task: &str| Ask {
        id: id.into(),
        task_id: Some(task.into()),
        kind: "question".into(),
        body: "One PR or four?".into(),
        state: "open".into(),
        options: vec!["One".into(), "Four".into()],
        ..Ask::default()
    };
    let task = |id: &str| Node {
        id: id.into(),
        title: id.into(),
        ..Node::default()
    };
    let led = Node {
        leader_run_id: Some("r_1".into()),
        phase: "draft".into(),
        ..task("t_0001")
    };
    let leader = Run {
        id: "r_1".into(),
        role: "leader".into(),
        state: "working".into(),
        ..Run::default()
    };
    let d = Data {
        nodes: vec![led, task("t_0009")],
        runs: [("r_1".into(), leader)].into(),
        loose_asks: vec![question("a_0002", "t_0001"), question("a_0003", "t_0009")],
        ..Data::default()
    };
    let shell = cx.update(|cx| nav::install(|_| Store::fake(d), cx));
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
    let mut draft = plan();
    draft.nodes[0].phase = "draft".into();
    cx.update(|cx| page.update(cx, |p, cx| p.show(draft, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window
            .find("plan-bar")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(bar.contains("还有 1 个问题等你回答"), "{bar}");
        assert!(bar.contains("负责人还在改这份计划"), "{bar}");
        assert!(
            window.try_find("ask-a_0003").is_none(),
            "another task's question"
        );
        // The button said "approve once it stops" and took the click (Mac mini 12/22).
        window.click("plan-approve", cx);
        window.click("ask-a_0002-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(calls(cx, &shell.store, "plan.approve").is_empty());
    let answers = calls(cx, &shell.store, "ask.answer");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].params["text"], "Four");

    // Sent back: no review is open, and the page still says who has the plan.
    let mut sent_back = plan();
    sent_back.nodes[0].phase = "draft".into();
    sent_back.reviews.clear();
    cx.update(|cx| page.update(cx, |p, cx| p.show(sent_back, cx)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let bar = window.find("plan-bar");
        let bar = bar.label().unwrap_or_default();
        assert!(bar.contains("负责人正在写这份计划"), "{bar}");
        assert!(window.try_find("plan-approve").is_none());
    })
    .unwrap();
}

/// One plan told the same thing four times over four screens (Mac mini 12/22).
#[gpui_kit::test]
fn the_tasks_own_brief_is_folded_and_opens_on_a_click(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    let brief = "加标签\n还要能搜\n旧文件照样能用\n写进 README\n\n";
    if let Some(doc) = d.doc.as_mut() {
        doc.markdown = MD.replacen("## Plan", &format!("{brief}## Plan"), 1);
        for s in doc.sections.iter_mut().filter(|s| s.line > 0) {
            s.line += 5;
        }
    }
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    let text = |cx: &mut TestAppContext| page.read_with(cx, |p, cx| p.doc.rendered(cx));
    let folded = text(cx);
    assert!(!folded.contains("旧文件照样能用"), "{folded}");
    assert!(folded.contains("先做后端"), "{folded}");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("plan-brief-toggle", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(text(cx).contains("旧文件照样能用"));
}

/// P9 (12/22): the comment column cut size, model and what a task waits for off the table.
#[gpui_kit::test]
fn a_narrow_window_with_open_comments_keeps_every_column(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx);
    let mut d = plan();
    d.threads = vec![super::data::Thread {
        id: "th_1".into(),
        task_id: "t_0001".into(),
        field: Field::PlanProse,
        quote: "重试三次".into(),
        anchor: Some(super::data::Anchor { start: 5, end: 9 }),
        label: None,
        state: "open".into(),
        comments: Vec::new(),
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    cx.simulate_window_resize(handle.into(), size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("plan-column").is_none());
        assert!(window.try_find("plan-card-th_1").is_some());
        let talk = window.find("table-talk-t_0002").bounds();
        assert!(talk.right() <= px(900.), "{talk:?}");
    })
    .unwrap();
    // Room for both again: the column is back, and still nothing of the table is behind it.
    cx.simulate_window_resize(handle.into(), size(px(1010.), px(700.)));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        for _ in 0..3 {
            window.render_frame(cx);
        }
        let column = window.find("plan-column").bounds();
        let talk = window.find("table-talk-t_0002").bounds();
        assert!(talk.right() <= column.left(), "{talk:?} {column:?}");
    })
    .unwrap();
}
