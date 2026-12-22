#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Comments on a diff (protocol 1.42): stored with their lines, all or none, and the same after a
//! replay of the event log.

use captain_core::domains::comments::ThreadIdParams;
use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{
    CodeCommentInput, CodeSide, CodeSpot, CommentField, CommentListParams, CommentThreadState,
    Core, Ctx, ReviewParams,
};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-22T12:00:00.000Z")
}

fn on(line: u32, end_line: u32, side: CodeSide) -> CodeCommentInput {
    CodeCommentInput {
        at: CodeSpot {
            path: "src/a.rs".into(),
            side,
            line,
            end_line,
        },
        quote: "let n = 3;".into(),
        prefix: "fn a() {".into(),
        suffix: "}".into(),
        body: "why?".into(),
    }
}

fn list(core: &Core, task: &str) -> Vec<captain_core::CommentThread> {
    core.comment_list(&CommentListParams {
        task_id: Some(task.to_owned()),
        ..CommentListParams::default()
    })
    .unwrap()
}

#[test]
fn kept_with_their_lines_never_orphaned_and_replayed() {
    let mut core = Core::open_in_memory().unwrap();
    let p = TaskCreateParams {
        title: "t".into(),
        ..TaskCreateParams::default()
    };
    let task = core.task_create(&ctx(), &p).unwrap().result.task.id;
    let review = |comments| ReviewParams {
        task_id: task.clone(),
        comments,
    };
    let bad = review(vec![on(1, 1, CodeSide::New), on(5, 4, CodeSide::New)]);
    assert!(core.comment_review(&ctx(), &bad).is_err());
    assert!(list(&core, &task).is_empty(), "all or none");

    let good = review(vec![on(3, 5, CodeSide::New), on(7, 7, CodeSide::Old)]);
    core.comment_review(&ctx(), &good).unwrap();
    let all = list(&core, &task);
    assert_eq!(all.len(), 2);
    let shown: Vec<String> = all
        .iter()
        .map(|t| t.code.as_ref().unwrap().to_string())
        .collect();
    assert!(shown.contains(&"src/a.rs:3-5".to_owned()), "{shown:?}");
    assert!(shown.contains(&"src/a.rs:7 (old file)".to_owned()));
    for t in &all {
        assert_eq!(t.field, CommentField::Code);
        assert_eq!(t.state, CommentThreadState::Open);
        assert!(t.anchor.is_none());
        assert_eq!((t.prefix.as_str(), t.suffix.as_str()), ("fn a() {", "}"));
    }
    let one = ThreadIdParams {
        thread_id: all[0].id.clone(),
    };
    let after = core.comment_resolve(&ctx(), &one).unwrap().result.thread;
    assert_eq!(after.state, CommentThreadState::Resolved);
    assert!(after.code.is_some());
    assert!(core.check_state().unwrap().replay.is_empty());
}
