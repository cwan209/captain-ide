//! Luke 12/24: after his comments he could not tell whether the leader was still writing the plan
//! or was done.
#![allow(clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root};

use super::answers::Answers;
use super::data::{Comment, Field, PlanData, Thread};
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use crate::store::Store;
use crate::store::model::{Data, Node, Run};

struct Page {
    handle: WindowHandle<Root>,
    view: Entity<PlanPage>,
    store: Entity<Store>,
}

impl Page {
    fn new(cx: &mut TestAppContext) -> Self {
        let (handle, view, store) = open(cx);
        cx.update(|cx| cx.set_global(Answers::default()));
        Self {
            handle,
            view,
            store,
        }
    }

    /// The leader, as the store has it.
    fn leader(&self, status: &str, cx: &mut TestAppContext) {
        let root = Node {
            id: "t_0001".into(),
            phase: "draft".into(),
            leader_run_id: Some("r_1".into()),
            ..Node::default()
        };
        let run = Run {
            id: "r_1".into(),
            role: "leader".into(),
            state: "idle".into(),
            agent_status: Some(status.into()),
            ..Run::default()
        };
        let data = Data {
            nodes: vec![root],
            runs: [("r_1".into(), run)].into(),
            ..Data::default()
        };
        cx.update(|cx| self.store.update(cx, |s, cx| s.set_data(data, cx)));
        cx.run_until_parked();
    }

    fn land(&self, data: PlanData, cx: &mut TestAppContext) {
        cx.update(|cx| {
            self.view.update(cx, |p, cx| {
                p.data = data;
                p.landed(cx);
            });
        });
        cx.run_until_parked();
    }

    /// The bar's words, and which of its buttons can be pressed.
    fn bar(&self, cx: &mut TestAppContext) -> (String, Vec<&'static str>) {
        cx.update_window(self.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let mut said = window.find("plan-bar").label().unwrap().to_owned();
            if let Some(news) = window.try_find("plan-bar-brief") {
                let (head, rest) = said.split_once('\n').unwrap_or((&said, ""));
                let news = news.label().unwrap();
                if !rest.starts_with(news) {
                    said = format!("{head}\n{news}\n{rest}");
                }
            }
            let all = ["plan-approve", "plan-go-on"];
            let there = all.into_iter().filter(|id| window.try_find(*id).is_some());
            (said, there.collect())
        })
        .unwrap()
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        cx.update_window(self.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn ago(secs: i64) -> String {
    let at = jiff::Timestamp::now().as_second() - secs;
    format!("{:.3}", jiff::Timestamp::from_second(at).unwrap())
}

fn commented(said: &[(&str, i64)]) -> Thread {
    let comments = said.iter().enumerate().map(|(i, (who, secs))| Comment {
        id: format!("c_{i}"),
        author: (*who).into(),
        body: "分成几层".into(),
        created_at: ago(*secs),
    });
    Thread {
        spot: None,
        id: "ct_1".into(),
        task_id: "t_0001".into(),
        field: Field::Node,
        quote: String::new(),
        anchor: None,
        label: None,
        state: "open".into(),
        comments: comments.collect(),
    }
}

#[gpui_kit::test]
fn the_bar_follows_a_comment_to_the_new_plan(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.leader("working", cx);
    let mut data = plan();
    data.threads = vec![commented(&[("user", 200)])];
    p.land(data.clone(), cx);
    let (said, _) = p.bar(cx);
    assert!(
        said.starts_with("负责人正在按你的 1 条评论改计划\n3 分钟前你发的"),
        "{said}"
    );
    // The old plan is not approved by mistake.
    p.click("plan-approve", cx);
    assert!(calls(cx, &p.store, "plan.approve").is_empty());

    data.threads = vec![commented(&[("user", 200), ("run:r_1", 5)])];
    data.nodes.push(super::data::fixtures::node(
        "t_0003",
        Some("t_0001"),
        "前端",
    ));
    p.land(data, cx);
    p.leader("idle", cx);
    let (said, buttons) = p.bar(cx);
    assert!(
        said.starts_with("新计划写好了，等你批准\n任务：加了 1 个"),
        "{said}"
    );
    assert_eq!(buttons, ["plan-approve"]);

    // Two lines, however much there is to say; the rest after a click (Mac mini 12/24).
    let shows = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(p.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    assert!(shows("plan-bar-brief", cx) && !shows("plan-changed", cx));
    p.click("plan-bar-more", cx);
    assert!(!shows("plan-bar-brief", cx) && shows("plan-changed", cx));
    p.click("plan-bar-more", cx);
    assert!(shows("plan-bar-brief", cx));
}

#[gpui_kit::test]
fn a_leader_that_stopped_can_be_told_to_go_on(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.leader("idle", cx);
    let mut data = plan();
    data.threads = vec![commented(&[("user", 200)])];
    p.land(data, cx);
    let (said, buttons) = p.bar(cx);
    assert!(
        said.starts_with("负责人停下来了，你还有 1 条评论没回答"),
        "{said}"
    );
    assert!(buttons.contains(&"plan-go-on"), "{buttons:?}");
    p.click("plan-go-on", cx);
    let sent = calls(cx, &p.store, "run.send");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].params["id"], "r_1");
    // It takes a moment to begin: no second press meanwhile.
    let (said, buttons) = p.bar(cx);
    assert!(!buttons.contains(&"plan-go-on"));
    assert!(said.starts_with("正在把你的 1 条评论交给负责人"), "{said}");
    // Nor an approval of a plan it is about to change.
    p.click("plan-approve", cx);
    assert!(calls(cx, &p.store, "plan.approve").is_empty());
}

#[gpui_kit::test]
fn a_plan_sent_back_says_where_it_is_and_what_came_back(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    let first = plan();
    p.leader("working", cx);
    let mut away = first.clone();
    let mut ask = away.reviews.remove(0);
    ask.answer = Some("先做后端".into());
    ask.answered_at = Some(ago(400));
    away.answered = vec![ask];
    p.land(away.clone(), cx);
    let (said, buttons) = p.bar(cx);
    assert!(said.starts_with("负责人正在按你的要求改计划"), "{said}");
    assert!(buttons.is_empty(), "{buttons:?}");

    p.leader("idle", cx);
    let (said, buttons) = p.bar(cx);
    assert!(
        said.starts_with("负责人停下来了，改好的计划还没交上来"),
        "{said}"
    );
    assert_eq!(buttons, ["plan-go-on"]);

    let mut back = first;
    back.answered = away.answered;
    back.reviews[0].id = "a_0002".into();
    back.nodes[1].title = "后端和接口".into();
    p.land(back, cx);
    let (said, buttons) = p.bar(cx);
    assert!(
        said.starts_with("新计划写好了，等你批准\n任务：改了 1 个"),
        "{said}"
    );
    assert_eq!(buttons, ["plan-approve"]);
}
