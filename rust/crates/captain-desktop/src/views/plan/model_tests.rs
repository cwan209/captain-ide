use super::super::data::fixtures::node;
use super::super::data::{Anchor, Comment, Field, Plan, PlanDoc, ReviewAsk, Section};
use super::*;

fn data() -> PlanData {
    let mut a = node("t_a", Some("t_r"), "后端");
    a.brief = "重试三次".into();
    a.wave = Some(0);
    a.model = Some("sonnet".into());
    let mut b = node("t_b", Some("t_r"), "前端");
    b.wave = Some(0);
    let mut c = node("t_c", Some("t_r"), "整合");
    c.wave = Some(1);
    let mut a1 = node("t_a1", Some("t_a"), "接口");
    a1.wave = Some(0);
    let mut root = node("t_r", None, "登录改版");
    root.version = 4;
    PlanData {
        root_id: "t_r".into(),
        nodes: vec![root, a, a1, b, c],
        doc: Some(PlanDoc {
            plan: Some(Plan {
                mockup: None,
                prose: String::new(),
                version: 1,
                parts: None,
            }),
            markdown: "# 登录改版\n\n### 1 后端\n\n重试三次\n".into(),
            sections: vec![
                Section {
                    task_id: "t_a".into(),
                    field: Field::Title,
                    line: 2,
                    col: 6,
                },
                Section {
                    task_id: "t_a".into(),
                    field: Field::Brief,
                    line: 4,
                    col: 0,
                },
            ],
        }),
        ..PlanData::default()
    }
}

fn thread(id: &str, field: Field, anchor: Option<Anchor>, state: &str) -> Thread {
    Thread {
        spot: None,
        id: id.into(),
        task_id: "t_a".into(),
        field,
        quote: if field == Field::Node {
            String::new()
        } else {
            "三次".into()
        },
        anchor,
        label: None,
        state: state.into(),
        comments: vec![Comment {
            id: "c".into(),
            author: "user".into(),
            body: "五次吧".into(),
            ..Comment::default()
        }],
    }
}

#[test]
fn no_bar_without_an_open_review() {
    assert!(bar(&data()).is_none());
}

#[test]
fn the_bar_says_what_approve_would_refuse_and_who_wrote_the_note() {
    let mut d = data();
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        task_id: Some("t_r".into()),
        kind: "plan_review".into(),
        author: "captain".into(),
        body: "请审核\nSend it back to Quoll\n---\n先做后端".into(),
        ..ReviewAsk::default()
    }];
    d.nodes[3].acceptance = String::new();
    d.threads = vec![thread(
        "ct_1",
        Field::Brief,
        Some(Anchor { start: 2, end: 4 }),
        "open",
    )];
    let b = bar(&d).unwrap_or_else(|| unreachable!());
    assert_eq!(
        b.lines,
        [
            // Four drafts, one of them a group.
            "计划等你批准 · 3 个子任务",
            "1 个缺说明或完成条件：前端",
            "1 条评论没解决",
        ]
    );
    assert_eq!(b.note.as_deref(), Some("Quoll：先做后端"));
    assert!(b.can_send_back);
    assert_eq!(b.approve.call.params["expectVersion"], 4);
}

#[test]
fn the_bar_says_when_the_plan_changed_after_it_was_submitted() {
    let mut d = data();
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        task_id: Some("t_r".into()),
        kind: "plan_review".into(),
        author: "captain".into(),
        body: "请审核\n---\n两个子任务".into(),
        created_at: "2026-12-20T11:00:18.656Z".into(),
        ..ReviewAsk::default()
    }];
    let line = |d: &PlanData| bar(d).unwrap_or_else(|| unreachable!()).moved;
    for n in &mut d.nodes {
        n.updated_at = "2026-12-20T11:00:17.000Z".into();
    }
    assert_eq!(line(&d), None);
    // A restart brought the leader back.
    d.nodes[0].updated_at = "2026-12-20T11:00:50.000Z".into();
    assert_eq!(line(&d), None);
    d.nodes[1].updated_at = "2026-12-20T11:00:52.100Z".into();
    d.nodes[2].updated_at = "2026-12-20T11:00:53.000Z".into();
    // The leader acting on the automatic check, before the person wrote anything.
    assert_eq!(line(&d), None);
    let mut t = thread("ct_1", Field::Node, None, "open");
    t.comments[0].created_at = "2026-12-20T11:00:52.000Z".into();
    d.threads = vec![t];
    assert_eq!(
        line(&d).as_deref(),
        Some("计划交上来以后又改过（2 个任务），上面的说明可能对不上了")
    );
}

#[test]
fn cards_follow_the_document_with_settled_ones_last() {
    let mut d = data();
    d.threads = vec![
        thread("ct_gone", Field::Brief, None, "orphaned"),
        thread(
            "ct_brief",
            Field::Brief,
            Some(Anchor { start: 2, end: 4 }),
            "open",
        ),
        thread("ct_node", Field::Node, None, "open"),
        thread(
            "ct_done",
            Field::Brief,
            Some(Anchor { start: 2, end: 4 }),
            "resolved",
        ),
    ];
    let c = cards(&d);
    let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["ct_node", "ct_brief", "ct_gone", "ct_done"]);
    assert_eq!(c[0].quote, "后端");
    assert_eq!(c[1].comments, [("你".to_owned(), "五次吧".to_owned())]);
    let md = d.doc.as_ref().map_or("", |x| x.markdown.as_str());
    assert_eq!(c[1].range.clone().map(|r| &md[r]), Some("三次"));
    assert!(c[2].orphaned && !c[3].orphaned && c[3].resolved);
    d.threads[1].quote = "复用现有 `load` / **save**".into();
    assert_eq!(cards(&d)[1].quote, "复用现有 load / save");
    // Its task was merged away: the card says so, it does not quote nothing.
    d.threads = vec![thread("ct_node", Field::Node, None, "open")];
    d.threads[0].task_id = "t_gone".into();
    let c = cards(&d);
    assert!(c[0].orphaned);
    assert_eq!(c[0].quote, "已经不在计划里的任务");
}

/// Mac mini check: the bar signed a leader's note "agent" while its comments said 负责人.
/// The daemon anchors it to no words of the plan, so nothing may call it lost for that.
#[test]
fn a_comment_on_the_mockup_names_its_page_and_what_was_clicked() {
    let mut d = data();
    d.doc.as_mut().unwrap().plan.as_mut().unwrap().mockup =
        serde_json::from_value(serde_json::json!({
            "hash": "a", "pages": [{"title": "首页", "at": "#home"}],
        }))
        .unwrap();
    let on = |page: &str, quote: &str| {
        let mut t = thread("m", Field::Mockup, None, "open");
        t.quote = quote.into();
        t.spot = Some(Spot {
            page: page.into(),
            ..Spot::default()
        });
        t
    };
    d.threads = vec![on("#home", ""), on("#home", "慢慢来"), on("#prices", "")];
    let cards = cards(&d);
    let quotes: Vec<_> = cards.iter().map(|c| c.quote.as_str()).collect();
    // `#prices` is a page that a newer mockup has no more.
    assert_eq!(
        quotes,
        ["Mockup · 首页", "Mockup · 首页 · 慢慢来", "Mockup · prices"]
    );
    assert!(cards.iter().all(|c| !c.orphaned && !c.loose));
}

#[test]
fn a_leaders_note_is_signed_as_in_its_comments() {
    let mut d = data();
    d.runs.insert(
        "r_1".into(),
        crate::views::plan::data::RunInfo {
            id: "r_1".into(),
            role: "leader".into(),
            purpose: None,
            ..Default::default()
        },
    );
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        task_id: Some("t_r".into()),
        kind: "plan_review".into(),
        author: "run:r_1".into(),
        body: "请审核\n---\n拆成三步".into(),
        created_at: String::new(),
        ..ReviewAsk::default()
    }];
    let note = bar(&d).unwrap_or_else(|| unreachable!()).note;
    assert_eq!(note.as_deref(), Some("负责人：拆成三步"));

    // What the daemon warns of below the note is not the leader's, and stood there in English.
    d.reviews[0]
        .body
        .push_str("\n\nThis plan has more than four tasks side by side, in no groups.");
    let b = bar(&d).unwrap_or_else(|| unreachable!());
    assert_eq!(b.note.as_deref(), Some("负责人：拆成三步"));
    let warning = "这份计划有一层超过四个任务，没有分组。";
    assert!(b.lines.iter().any(|l| l == warning), "{:?}", b.lines);
}

#[test]
fn a_task_that_ran_without_a_plan_says_so() {
    let mut d = data();
    assert_eq!(no_plan(&d), None, "it has subtasks");
    d.nodes.truncate(1);
    d.nodes[0].phase = "draft".into();
    assert_eq!(no_plan(&d), None, "it may still get a plan");
    d.nodes[0].phase = "approved".into();
    let mut written = d.clone();
    let plan = written.doc.as_mut().and_then(|p| p.plan.as_mut());
    plan.unwrap_or_else(|| unreachable!()).prose = "先写测试".into();
    assert_eq!(no_plan(&written), None, "one task, with a written plan");
    assert!(no_plan(&d).is_some_and(|l| l.contains("没有另外做计划")));
}

#[test]
fn a_comment_on_a_deleted_task_waits_for_no_reply() {
    let mut d = data();
    d.threads = vec![thread("ct_node", Field::Node, None, "open")];
    assert_eq!(d.unanswered(), 1);
    let task = d.threads[0].task_id.clone();
    d.nodes.retain(|n| n.id != task);
    assert_eq!(d.unanswered(), 0);
}
