//! Headless UI tests of the plan tab: real pointer and key events through GPUI's test platform,
//! on a fake store that records the calls.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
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

fn plan() -> PlanData {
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
        }],
        loaded: true,
        ..PlanData::default()
    }
}

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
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

fn calls(cx: &mut TestAppContext, store: &Entity<Store>, method: &str) -> Vec<FakeCall> {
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
