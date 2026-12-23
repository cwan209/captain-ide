//! Headless tests of comments in a task's diff: writing, keeping, sending, answers.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use captain_desktop::views::code::half::take_in;
use captain_desktop::views::code::review::Drafts;
use captain_desktop::views::code::view::CodeView;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::component::diff::{DiffLineRange, DiffSide};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, Window, WindowHandle, base::Root, px, size,
};
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,3 @@\n keep\n-old\n+new\n+more\n";

const REWRITTEN: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+other\n";

struct Page {
    app: support::TestApp,
    handle: WindowHandle<Root>,
    view: Entity<CodeView>,
    offline: Rc<Cell<bool>>,
    /// The file changed since it was opened: 1 its text, 2 no change left.
    moved: Rc<Cell<u8>>,
}

fn thread(id: &str, state: &str, path: &str, quote: &str) -> Value {
    json!({"id": id, "field": "code", "state": state, "quote": quote,
        "code": {"path": path, "side": "new", "line": 2, "endLine": 2},
        "comments": [{"author": "user", "body": "为什么改"}, {"author": "run:r_1", "body": "改好了"}]})
}

fn open(cx: &mut TestAppContext, intent: &str, threads: Value) -> Page {
    open_in(cx, intent, threads, 900.)
}

fn open_in(cx: &mut TestAppContext, intent: &str, threads: Value, height: f32) -> Page {
    let mut data = support::sample();
    for n in data.nodes.iter_mut().filter(|n| n.id == "t_a") {
        intent.clone_into(&mut n.intent);
    }
    let app = support::open(cx, data);
    let offline = Rc::new(Cell::new(false));
    let off = offline.clone();
    let moved = Rc::new(Cell::new(0));
    let step = moved.clone();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => {
                        let patch = if step.get() == 0 { PATCH } else { REWRITTEN };
                        let mut d = json!({"taskId": "t_a", "view": "worktree", "base": null, "head": null,
                        "truncated": false, "note": null, "pending": [], "overlaps": [],
                        "patch": params["path"].as_str().map(|_| patch),
                        "files": [{"path": "src/a.rs", "oldPath": null, "status": "modified",
                            "additions": 2, "deletions": 1, "binary": false, "tasks": ["t_a"]}]});
                        if step.get() == 2 {
                            d["files"] = json!([]);
                        }
                        d
                    }
                    "comment.list" => json!({"threads": threads}),
                    "comment.review" | "comment.reply" if off.get() => {
                        return Err(CaptainError::new(ErrorCode::Internal, "no"));
                    }
                    "comment.review" => {
                        json!({"threads": [], "to": "agent", "runId": "r_1", "reopened": false})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    let mut made = None;
    let handle = cx.open_window(
        size(px(1200.), px(height)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| CodeView::new("t_a", cx));
            made = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    let page = Page {
        app,
        handle,
        view: made.unwrap(),
        offline,
        moved,
    };
    page.with(cx, |w, cx| w.click(("code-row", 0usize), cx));
    page
}

impl Page {
    fn with<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        let out = cx
            .update_window(self.handle.into(), |_, w, cx| {
                w.render_frame(cx);
                f(w, cx)
            })
            .unwrap();
        cx.run_until_parked();
        out
    }

    /// What the diff's + does for one new-side line.
    fn comment_on(&self, cx: &mut TestAppContext, line: usize) {
        let notes = cx.update(|cx| self.view.read(cx).notes().clone());
        let at = DiffLineRange::new("src/a.rs", DiffSide::Modified, line, line);
        self.with(cx, |w, cx| {
            notes.update(cx, |n, cx| n.comment_on(&at, PATCH, w, cx));
        });
    }

    fn typed(&self, cx: &mut TestAppContext, text: &str) {
        self.with(cx, |w, cx| w.input(text, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.with(cx, |w, cx| w.press(key, cx));
    }

    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.with(cx, |w, cx| w.click(id, cx));
    }

    fn shows(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = id.to_owned();
        self.with(cx, |w, _| w.try_find(id).is_some())
    }

    fn sent(&self, cx: &mut TestAppContext, method: &str) -> Vec<Value> {
        let calls = self.app.calls(cx);
        let of = calls.iter().filter(|c| c.method == method);
        of.map(|c| c.params.clone()).collect()
    }
}

#[gpui_kit::test]
fn enter_sends_one_comment_with_its_line_and_code(cx: &mut TestAppContext) {
    let p = open(cx, "todo", json!([]));
    p.comment_on(cx, 2);
    assert!(p.shows(cx, "code-note-new"));
    p.press(cx, "enter");
    assert!(p.sent(cx, "comment.review").is_empty(), "nothing typed");
    p.typed(cx, "叫别的名字");
    p.press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        },
    );
    assert_eq!(
        p.sent(cx, "comment.review"),
        [
            json!({"taskId": "t_a", "comments": [{"path": "src/a.rs", "side": "new", "line": 2,
            "endLine": 2, "quote": "new",
            "prefix": "keep", "suffix": "more", "body": "叫别的名字"}]})
        ]
    );
    assert!(!p.shows(cx, "code-note-new"));
    assert!(p.shows(cx, "code-notes-notice"));
    assert!(!p.shows(cx, "code-notes-send-all"));
    // The key sent the comment and did nothing else.
    for other in ["plan.approve", "ask.decide", "task.update", "run.send"] {
        assert!(p.sent(cx, other).is_empty(), "{other}");
    }
}

#[gpui_kit::test]
fn several_comments_wait_and_go_out_together(cx: &mut TestAppContext) {
    let p = open(cx, "todo", json!([]));
    p.comment_on(cx, 2);
    p.typed(cx, "one");
    p.press(cx, "escape");
    assert!(p.shows(cx, "code-note-draft:1"), "Esc keeps the words");
    p.comment_on(cx, 3);
    p.typed(cx, "two");
    // Another box takes over: what was typed stays.
    p.comment_on(cx, 1);
    p.typed(cx, "three");
    p.offline.set(true);
    p.click(cx, "code-notes-send-all");
    assert_eq!(p.sent(cx, "comment.review").len(), 1);
    assert!(p.shows(cx, "code-note-draft:3"), "a failed send keeps them");
    p.offline.set(false);
    p.click(cx, "code-notes-send-all");
    let sent = p.sent(cx, "comment.review");
    let bodies: Vec<&str> = sent[1]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, ["one", "two", "three"]);
    assert!(!p.shows(cx, "code-notes-send-all"));
}

#[gpui_kit::test]
fn answers_show_under_the_comment_and_can_be_answered(cx: &mut TestAppContext) {
    let p = open(
        cx,
        "done",
        json!([thread("ct_1", "open", "src/a.rs", "new")]),
    );
    let said = p.with(cx, |w, _| {
        w.find("code-comment-ct_1-1").label().unwrap().to_owned()
    });
    assert!(said.ends_with("改好了"), "{said}");
    p.click(cx, "code-reply-ct_1");
    p.typed(cx, "谢谢");
    p.offline.set(true);
    p.press(cx, "enter");
    p.offline.set(false);
    p.press(cx, "enter");
    let reply = json!({"threadId": "ct_1", "body": "谢谢"});
    assert_eq!(p.sent(cx, "comment.reply"), [reply.clone(), reply]);
    p.click(cx, "code-resolve-ct_1");
    assert_eq!(p.sent(cx, "comment.resolve"), [json!({"threadId": "ct_1"})]);
}

#[gpui_kit::test]
fn comments_on_changed_code_stay_findable(cx: &mut TestAppContext) {
    let p = open(
        cx,
        "todo",
        json!([
            thread("ct_1", "open", "src/a.rs", "rewritten since"),
            thread("ct_2", "resolved", "src/a.rs", "new"),
            thread("ct_3", "open", "src/gone.rs", "x"),
        ]),
    );
    // Under the file's header; the resolved one is folded to a line.
    assert!(p.shows(cx, "code-comment-ct_1-0"));
    assert!(!p.shows(cx, "code-comment-ct_2-0"));
    p.click(cx, "code-thread-fold-ct_2");
    assert!(p.shows(cx, "code-comment-ct_2-0"));
    // A file the diff no longer lists keeps a row while it has open comments.
    p.with(cx, |w, cx| w.click(("code-gone", 0usize), cx));
    assert!(p.shows(cx, "code-comment-ct_3-0"));
}

#[gpui_kit::test]
fn leaving_the_file_keeps_a_comment_half_written(cx: &mut TestAppContext) {
    let p = open(
        cx,
        "todo",
        json!([thread("ct_3", "open", "src/gone.rs", "x")]),
    );
    p.comment_on(cx, 2);
    p.typed(cx, "half");
    p.with(cx, |w, cx| w.click(("code-gone", 0usize), cx));
    p.with(cx, |w, cx| w.click(("code-row", 0usize), cx));
    assert!(p.shows(cx, "code-note-draft:1"));
}

/// Quitting closes no box.
#[gpui_kit::test]
fn what_is_half_written_survives_a_restart(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let restart = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.set_global(Drafts::default());
            captain_desktop::ui::draft::install(home.path(), cx);
            take_in(cx);
        });
    };
    restart(cx);
    let p = open(
        cx,
        "todo",
        json!([thread("ct_1", "open", "src/a.rs", "new")]),
    );
    p.comment_on(cx, 2);
    p.typed(cx, "half");
    restart(cx);
    let unsent = cx.update(|cx| cx.global::<Drafts>().of("t_a").to_vec());
    assert_eq!(unsent.len(), 1);
    assert_eq!((unsent[0].at.line, &*unsent[0].body), (2, "half"));
    // Taken in once: the next start does not add it again.
    restart(cx);
    assert!(cx.update(|cx| cx.global::<Drafts>().of("t_a").is_empty()));

    p.click(cx, "code-reply-ct_1");
    p.typed(cx, "wait");
    restart(cx);
    let p = open(
        cx,
        "todo",
        json!([thread("ct_1", "open", "src/a.rs", "new")]),
    );
    p.click(cx, "code-reply-ct_1");
    p.press(cx, "enter");
    assert_eq!(p.sent(cx, "comment.reply")[0]["body"], "wait");
}

/// The agent writes on while the person types: the words and the caret stay where they are, also
/// once the line, or the file's whole change, is gone.
#[gpui_kit::test]
fn a_diff_that_changes_leaves_the_comment_being_written_alone(cx: &mut TestAppContext) {
    let p = open(cx, "todo", json!([]));
    p.comment_on(cx, 2);
    p.typed(cx, "half");
    for step in [1, 2] {
        p.moved.set(step);
        cx.update(|cx| p.view.update(cx, |v, cx| v.refresh(true, cx)));
        cx.run_until_parked();
        p.typed(cx, " more");
    }
    p.press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        },
    );
    let sent = p.sent(cx, "comment.review");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["comments"][0]["body"], "half more more", "{sent:?}");
}

/// Mac mini 12/23: "the task is open again" was still there after the task was done again.
#[gpui_kit::test]
fn what_sending_did_is_not_said_any_more_once_the_task_is_done(cx: &mut TestAppContext) {
    let p = open(cx, "done", json!([]));
    p.comment_on(cx, 2);
    p.typed(cx, "why");
    p.click(cx, "code-note-send");
    assert!(p.shows(cx, "code-notes-notice"));
    for (n, intent, said) in [(1, "done", true), (2, "todo", true), (3, "done", false)] {
        let mut d = support::sample();
        for n in d.nodes.iter_mut().filter(|n| n.id == "t_a") {
            intent.clone_into(&mut n.intent);
        }
        d.bumps.insert("task".into(), n);
        p.app.set_data(cx, d);
        assert_eq!(p.shows(cx, "code-notes-notice"), said, "{intent}");
    }
}

/// Mac mini 12/23: opened at the window's lower edge, the box had its buttons out of sight.
#[gpui_kit::test]
fn the_box_and_its_buttons_are_in_sight(cx: &mut TestAppContext) {
    let height = 260.;
    let p = open_in(cx, "todo", json!([]), height);
    let bottom = |cx: &mut TestAppContext| {
        p.with(cx, |_, _| ());
        p.with(cx, |w, _| {
            w.try_find("code-note-send")
                .map(|b| f32::from(b.bounds().bottom()))
        })
    };
    let in_sight = |b: Option<f32>| b.is_some_and(|b| b <= height);
    p.comment_on(cx, 2);
    let b = bottom(cx);
    assert!(in_sight(b), "opened: {b:?}");
    // It grows with its words.
    p.typed(cx, "one\ntwo\nthree\nfour");
    let b = bottom(cx);
    assert!(in_sight(b), "typed: {b:?}");
    // The agent writes on meanwhile.
    p.moved.set(1);
    cx.update(|cx| p.view.update(cx, |v, cx| v.refresh(true, cx)));
    cx.run_until_parked();
    let b = bottom(cx);
    assert!(in_sight(b), "refreshed: {b:?}");
}

/// Mac mini 12/23: scrolled past the cards under the file's header, a new diff went back to them.
#[gpui_kit::test]
fn a_new_diff_does_not_go_back_to_the_cards_on_top(cx: &mut TestAppContext) {
    let gone = |id: &str| thread(id, "open", "src/a.rs", "no such line");
    let p = open_in(cx, "todo", json!([gone("c_1"), gone("c_2")]), 300.);
    let first = "code-note-thread:c_1";
    let at_top = |cx: &mut TestAppContext| {
        p.with(cx, |_, _| ());
        p.with(cx, |w, _| {
            w.try_find(first)
                .is_some_and(|c| f32::from(c.bounds().bottom()) > 100.)
        })
    };
    let step = |cx: &mut TestAppContext, n: u8| {
        p.moved.set(n);
        cx.update(|cx| p.view.update(cx, |v, cx| v.refresh(true, cx)));
        cx.run_until_parked();
    };
    assert!(at_top(cx));
    step(cx, 1);
    assert!(at_top(cx), "not scrolled: stays at the top");
    p.with(cx, |w, cx| {
        let by = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
        w.scroll("code-diff", by, cx);
    });
    assert!(!at_top(cx), "scrolled");
    step(cx, 0);
    assert!(!at_top(cx), "went back to the cards");
}
