#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names
)]
//! A leader splits and merges subtasks while the tree is worked on (Luke 12/26). What is built
//! stays the same: no acceptance criterion and no wait gets lost.

use captain_core::domains::comments::AddCommentParams;
use captain_core::domains::runs::CreateRunParams;
use captain_core::domains::tasks::{
    AddDepParams, HandedOnParams, MergeParams, SplitParams, TaskCreateParams, TaskPatch,
    TaskTreeParams, UpdateParams,
};
use captain_core::{
    CommentField, Core, Ctx, ReshapedHow, Size, Task, TaskIntent, TaskPhase, TaskVerify,
};
use captain_protocol::{CaptainError, ErrorCode};

const AT: &str = "2026-12-26T00:30:00.000Z";

fn leader() -> Ctx {
    Ctx::new("run:r_1", AT)
}

fn user() -> Ctx {
    Ctx::new("user", AT)
}

struct Tree {
    core: Core,
    root: String,
}

impl Tree {
    fn new() -> Self {
        let mut core = Core::open_in_memory().unwrap();
        let p = TaskCreateParams {
            title: "Shop".into(),
            phase: Some(TaskPhase::Approved),
            ..TaskCreateParams::default()
        };
        let root = core.task_create(&user(), &p).unwrap().result.task.id;
        Self { core, root }
    }

    fn add(&mut self, title: &str, acceptance: &str) -> String {
        let p = TaskCreateParams {
            title: title.into(),
            parent_id: Some(self.root.clone()),
            brief: Some(format!(
                "{title} for all.\n\n## For the agent\n\nsrc/{title}.rs"
            )),
            acceptance: Some(acceptance.into()),
            ..TaskCreateParams::default()
        };
        self.core.task_create(&user(), &p).unwrap().result.task.id
    }

    fn block(&mut self, first: &str, then: &str) {
        let p = AddDepParams {
            blocker_id: first.into(),
            blocked_id: then.into(),
        };
        self.core.task_add_dep(&user(), &p).unwrap();
    }

    fn get(&self, id: &str) -> Task {
        self.core.task_get(id).unwrap().task.task
    }

    fn say(&mut self, id: &str, field: CommentField, quote: &str, body: &str) {
        let p = AddCommentParams {
            task_id: id.into(),
            field,
            quote: Some(quote.into()),
            prefix: None,
            suffix: None,
            spot: None,
            body: body.into(),
            label: None,
        };
        self.core.comment_add(&user(), &p).unwrap();
    }

    /// Whether the agent of `id` reads `line` under its open comments.
    fn reads(&self, id: &str, line: &str) -> bool {
        let brief = self.core.task_brief(id).unwrap().brief;
        let open = brief.split("## Open comments").nth(1).unwrap_or_default();
        open.contains(line)
    }

    /// What `id` waits for, by title.
    fn waits(&self, id: &str) -> Vec<String> {
        let blockers = self.core.task_get(id).unwrap().blockers;
        let mut titles: Vec<String> = blockers.iter().map(|b| self.get(b).title).collect();
        titles.sort();
        titles
    }

    fn worker_on(&mut self, id: &str) {
        let p: CreateRunParams = serde_json::from_value(serde_json::json!({
            "taskId": id, "role": "worker", "adapter": "fake", "model": "haiku", "cwd": "/tmp",
            "runToken": format!("tok-{id}"), "logPath": "/tmp/x.log",
        }))
        .unwrap();
        self.core.run_create(&user(), &p).unwrap();
    }

    fn split(&mut self, id: &str, title: &str, criteria: &[usize]) -> Result<Task, CaptainError> {
        let p = SplitParams {
            id: id.into(),
            expect_version: self.get(id).version,
            title: title.into(),
            criteria: criteria.to_vec(),
            brief: "b".into(),
            why: "Too long for one worker".into(),
            size: Some(Size::M),
            ..SplitParams::default()
        };
        Ok(self.core.task_split(&leader(), &p)?.result.task)
    }

    fn merge(&mut self, id: &str, into: &str) -> Result<Task, CaptainError> {
        let p = MergeParams {
            id: id.into(),
            into: into.into(),
            why: "Both are minutes".into(),
            ..MergeParams::default()
        };
        Ok(self.core.task_merge(&leader(), &p)?.result.task)
    }

    fn titles(&self) -> Vec<String> {
        let p = TaskTreeParams {
            root_id: Some(self.root.clone()),
            ..TaskTreeParams::default()
        };
        let nodes = self.core.task_tree(&p).unwrap().nodes;
        nodes.into_iter().map(|n| n.task.title).collect()
    }
}

#[test]
fn a_split_moves_criteria_as_they_stand_and_whoever_waited_waits_for_both() {
    let mut t = Tree::new();
    let base = t.add("Base", "1. up");
    let list = t.add(
        "Orders",
        "1. Lists orders\n2. Exports PDF\n   on A4\n3. Finds one",
    );
    let mail = t.add("Mail", "1. sent");
    t.block(&base, &list);
    t.block(&list, &mail);
    t.worker_on(&list);

    let new = t.split(&list, "Export", &[2]).unwrap();
    assert_eq!(new.acceptance, "Exports PDF\n   on A4");
    assert_eq!((new.size, new.phase), (Some(Size::M), TaskPhase::Approved));
    assert_eq!(new.reshaped[0].how, ReshapedHow::SplitFrom);
    assert_eq!(new.reshaped[0].title, "Orders");
    assert_eq!(t.waits(&new.id), ["Base"]);
    assert_eq!(t.waits(&mail), ["Export", "Orders"]);
    assert_eq!(t.titles(), ["Shop", "Base", "Orders", "Export", "Mail"]);

    let old = t.get(&list);
    assert_eq!(old.acceptance, "1. Lists orders\n2. Finds one");
    assert!(
        old.brief
            .starts_with("Orders for all.\n\n## For the agent\n\nsrc/Orders.rs")
    );
    assert!(old.brief.contains("\"Export\" does it:\n- Exports PDF"));
    assert!(
        old.brief.contains("new numbers: 3 is 2 now."),
        "{}",
        old.brief
    );
    assert_eq!(old.reshaped[0].how, ReshapedHow::SplitInto);
}

#[test]
fn a_split_takes_known_criteria_and_leaves_some() {
    let mut t = Tree::new();
    let a = t.add("A", "1. x\n2. y");
    for wrong in [&[1, 2][..], &[3], &[]] {
        let e = t.split(&a, "B", wrong).unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Validation);
        assert!(e.body.message.contains("has 2 acceptance criteria"));
    }
    assert_eq!(t.get(&a).version, 0, "nothing changed");
}

#[test]
fn a_merge_keeps_every_criterion_and_wait() {
    let mut t = Tree::new();
    let base = t.add("Base", "1. up");
    let form = t.add("Form", "1. Saves\n2. Tests pass");
    let hint = t.add("Hint", "1. Tests pass\n2. Shows a hint");
    let mail = t.add("Mail", "1. sent");
    t.block(&base, &hint);
    t.block(&form, &hint);
    t.block(&hint, &mail);
    let p = UpdateParams {
        id: hint.clone(),
        expect_version: 0,
        patch: TaskPatch {
            verify: Some(TaskVerify::Own),
            ..TaskPatch::default()
        },
    };
    t.core.task_update(&user(), &p).unwrap();

    let one = t.merge(&hint, &form).unwrap();
    assert_eq!(one.acceptance, "1. Saves\n2. Tests pass\n3. Shows a hint");
    assert!(
        one.brief
            .starts_with("Form for all.\n\nHint for all.\n\n## For the agent")
    );
    assert!(one.brief.contains("### Also this: Hint"));
    assert!(one.brief.contains("1 is 2, 2 is 3."), "{}", one.brief);
    assert!(one.brief.ends_with("src/Hint.rs"));
    assert_eq!(one.brief.matches("## For the agent").count(), 1);
    assert_eq!(one.verify, Some(TaskVerify::Own));
    assert_eq!(one.reshaped[0].how, ReshapedHow::Merged);
    assert_eq!(t.waits(&form), ["Base"]);
    assert_eq!(t.waits(&mail), ["Form"]);
    assert_eq!(t.titles(), ["Shop", "Base", "Form", "Mail"]);
    let gone = t.get(&hint);
    assert_eq!(gone.intent, TaskIntent::Cancelled);
    assert!(gone.archived_at.is_some());
}

#[test]
fn work_that_began_is_not_merged_away_nor_made_to_wait() {
    let mut t = Tree::new();
    let (base, a, b) = (t.add("Base", "x"), t.add("A", "y"), t.add("B", "z"));
    t.worker_on(&a);
    let e = t.merge(&a, &b).unwrap_err();
    assert!(e.body.message.contains("a worker was on \"A\" already"));
    t.block(&base, &b);
    let e = t.merge(&b, &a).unwrap_err();
    assert!(e.body.message.contains("still waits for another task"));
    assert_eq!(t.waits(&b), ["Base"], "nothing changed");
    // A wait through a third task would turn into a circle.
    let (c, d) = (t.add("C", "c"), t.add("D", "d"));
    let mid = t.add("Mid", "m");
    t.block(&c, &mid);
    t.block(&mid, &d);
    assert_eq!(
        t.merge(&d, &c).unwrap_err().body.code,
        ErrorCode::Validation
    );
    assert_eq!(t.waits(&d), ["Mid"]);
}

#[test]
fn a_split_by_numbers_read_before_another_split_is_refused() {
    let mut t = Tree::new();
    let a = t.add("A", "1. a\n2. b\n3. c\n4. d");
    t.split(&a, "One", &[1]).unwrap();
    let mut p = SplitParams {
        id: a.clone(),
        expect_version: 0,
        title: "Two".into(),
        criteria: vec![2],
        brief: "b".into(),
        left: Some("Only c and d.".into()),
        why: "w".into(),
        ..SplitParams::default()
    };
    let e = t.core.task_split(&leader(), &p).unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Conflict);
    assert_eq!(t.titles(), ["Shop", "A", "One"]);
    p.expect_version = 1;
    p.criteria = vec![1];
    t.core.task_split(&leader(), &p).unwrap();
    let left = t.get(&a);
    assert_eq!(left.acceptance, "1. c\n2. d");
    assert!(left.brief.starts_with("Only c and d.\n\n## For the agent"));
    assert!(!left.brief.contains("src/A.rs"));
}

#[test]
fn putting_a_plan_right_before_the_work_uses_up_nothing() {
    let mut t = Tree::new();
    let a = t.add("A", "1. a\n2. b\n3. c\n4. d\n5. e\n6. f");
    for title in ["One", "Two", "Three"] {
        t.split(&a, title, &[1]).unwrap();
    }
    t.worker_on(&a);
    let late = t.split(&a, "Four", &[1]).unwrap();
    assert!(late.reshaped[0].under_way);
    let e = t.split(&a, "Five", &[1]).unwrap_err();
    assert!(e.body.message.contains("4 times already"));
}

#[test]
fn an_agent_stops_at_some_point_and_leaves_agreed_prs_alone() {
    let mut t = Tree::new();
    let a = t.add("A", "1. a\n2. b\n3. c\n4. d");
    t.worker_on(&a);
    let one = t.split(&a, "One", &[1]).unwrap();
    let two = t.split(&a, "Two", &[1]).unwrap().id;
    let e = t.split(&a, "Three", &[1]).unwrap_err();
    assert!(
        e.body.message.contains("2 times already"),
        "{}",
        e.body.message
    );
    t.worker_on(&one.id);
    t.merge(&two, &one.id).unwrap();
    let (x, y) = (t.add("X", "1. x\n2. y"), t.add("Y", "1. x\n2. y"));
    t.worker_on(&x);
    t.worker_on(&y);
    t.split(&x, "X2", &[2]).unwrap();
    let e = t.split(&y, "Y2", &[2]).unwrap_err();
    assert!(
        e.body
            .message
            .contains("this tree was split and merged 4 times")
    );
    // The person does as they like.
    let p = SplitParams {
        id: y,
        title: "Y2".into(),
        criteria: vec![2],
        brief: "b".into(),
        why: "w".into(),
        ..SplitParams::default()
    };
    t.core.task_split(&user(), &p).unwrap();

    let mut t = Tree::new();
    let p = UpdateParams {
        id: t.root.clone(),
        expect_version: 0,
        patch: TaskPatch {
            pr_per_subtask: Some(true),
            ..TaskPatch::default()
        },
    };
    t.core.task_update(&user(), &p).unwrap();
    let (a, b) = (t.add("A", "1. x\n2. y"), t.add("B", "z"));
    for e in [
        t.split(&a, "C", &[1]).unwrap_err(),
        t.merge(&a, &b).unwrap_err(),
    ] {
        assert!(e.body.message.contains("a PR the person approved"));
    }
}

/// A split gave a new wait to one that had begun on what was handed on; it never heard of it.
#[test]
fn one_that_began_on_what_was_handed_on_gets_no_new_wait() {
    let mut t = Tree::new();
    let (a, b) = (t.add("A", "1. a\n2. b"), t.add("B", "b"));
    let c = t.add("C", "c");
    t.block(&a, &b);
    t.block(&a, &c);
    let p = HandedOnParams {
        id: a.clone(),
        to: vec![b.clone(), c.clone()],
    };
    t.core.task_handed_on(&user(), &p).unwrap();
    t.worker_on(&a);
    t.worker_on(&b);
    let new = t.split(&a, "A2", &[2]).unwrap();
    assert_eq!(t.waits(&b), ["A"]);
    assert_eq!(t.waits(&c), ["A", "A2"], "it has not begun");
    assert!(!t.core.task_get(&c).unwrap().task.ready);
    assert_eq!(t.core.task_waiting_for(&new.id).unwrap().len(), 1);
    assert_eq!(t.core.check_state().unwrap().replay, Vec::<String>::new());
}

/// The person's words stood in nobody's brief after a merge or a split (exploratory HS191).
#[test]
fn what_the_person_wrote_on_a_task_goes_where_its_text_goes() {
    let mut t = Tree::new();
    let (list, form) = (
        t.add("List", "1. Lists orders\n2. Exports a file"),
        t.add("Form", "1. Saves\n2. Clears"),
    );
    t.say(&list, CommentField::Acceptance, "Exports a file", "as CSV");
    t.say(
        &list,
        CommentField::Acceptance,
        "Lists orders",
        "newest first",
    );
    t.say(&list, CommentField::Brief, "for all", "not for guests");
    let export = t.split(&list, "Export", &[2]).unwrap().id;
    assert!(t.reads(&export, "acceptance: \"Exports a file\"\n  - user: as CSV"));
    assert!(!t.reads(&list, "as CSV"));
    assert!(t.reads(&list, "newest first") && t.reads(&list, "not for guests"));
    assert!(!t.reads(&export, "newest first"));

    t.say(&export, CommentField::Title, "Export", "call it Download");
    t.say(&export, CommentField::Node, "", "keep it small");
    t.merge(&export, &form).unwrap();
    assert!(t.reads(&form, "acceptance: \"Exports a file\"\n  - user: as CSV"));
    assert!(t.reads(
        &form,
        "the task (it was on \"Export\")\n  - user: call it Download"
    ));
    assert!(t.reads(&form, "the task\n  - user: keep it small"));

    // A comment on both of what is parted stays with the task it was on.
    t.say(
        &form,
        CommentField::Acceptance,
        "Saves\n2. Clears",
        "at once",
    );
    let clear = t.split(&form, "Clear", &[2]).unwrap().id;
    assert!(t.reads(&form, "at once") && !t.reads(&clear, "at once"));
    assert_eq!(t.core.check_state().unwrap().replay, Vec::<String>::new());
}
