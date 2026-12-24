//! Headless tests of a patch file in a task's changes: drawn as the diff it holds.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::views::code::view::CodeView;
use gpui_kit::component::diff::{DiffAnnotation, DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, Window, WindowHandle, base::Root, px, size,
};
use serde_json::{Value, json};

const HELD: &str = "diff --git a/shop/cart.go b/shop/cart.go\n--- a/shop/cart.go\n+++ b/shop/cart.go\n@@ -4,3 +4,4 @@ package shop\n func Total() int {\n-\treturn 1\n+\tsum := 2\n+\treturn sum\n }\ndiff --git a/shop/till.go b/shop/till.go\n--- a/shop/till.go\n+++ b/shop/till.go\n@@ -1 +1 @@\n-old\n+new\n";

/// The diff of a new file `path` with `text` in it.
fn added(path: &str, text: &str) -> String {
    let n = text.lines().count();
    let lines = text.trim_end().replace('\n', "\n+");
    format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{n} @@\n+{lines}\n"
    )
}

struct Page {
    app: support::TestApp,
    handle: WindowHandle<Root>,
    view: Entity<CodeView>,
    /// The file's diff, and its text.
    now: Rc<RefCell<(String, String)>>,
}

fn open(cx: &mut TestAppContext, path: &str, status: &str, diff: &str, text: &str) -> Page {
    let app = support::open(cx, support::sample());
    let now = Rc::new(RefCell::new((diff.to_owned(), text.to_owned())));
    // A task without a repository has only files.
    let view = if status == "plain" {
        "none"
    } else {
        "worktree"
    };
    let (file, status, from) = (path.to_owned(), status.to_owned(), now.clone());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                let (diff, text) = from.borrow().clone();
                Ok(match method {
                    "code.diff" => json!({"taskId": "t_a", "view": view, "base": null,
                        "head": null, "truncated": false, "note": null, "pending": [],
                        "overlaps": [], "patch": params["path"].as_str().map(|_| &diff),
                        "files": [{"path": file, "oldPath": null, "status": status,
                            "additions": diff.len(), "deletions": 0, "binary": false,
                            "tasks": ["t_a"]}]}),
                    "code.tree" => json!({"root": {}, "truncated": false, "files": [file]}),
                    "code.read" => json!({"taskId": "t_a", "path": file, "content": text,
                        "size": text.len(), "binary": false, "truncated": false}),
                    "comment.list" => json!({"threads": []}),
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
        size(px(1200.), px(900.)),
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
        now,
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

    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.with(cx, |w, cx| w.click(id, cx));
    }

    fn shows(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = id.to_owned();
        self.with(cx, |w, _| w.try_find(id).is_some())
    }

    /// The patch file's line for one of the drawn diff's.
    fn line(&self, cx: &mut TestAppContext, path: &str, side: DiffSide, n: usize) -> usize {
        cx.update(|cx| {
            let at = DiffLineRange::new(path.to_owned(), side, n, n);
            let view = self.view.read(cx);
            view.inner()
                .unwrap()
                .outer("pr.patch", &at)
                .unwrap()
                .start()
        })
    }
}

#[gpui_kit::test]
fn a_new_patch_is_drawn_and_its_text_is_a_click_away(cx: &mut TestAppContext) {
    let p = open(cx, "pr.patch", "added", &added("pr.patch", HELD), HELD);
    assert!(p.shows(cx, "patch-diff"));
    assert!(p.shows(cx, "patch-files"), "two files to jump to");
    assert!(!p.shows(cx, "code-diff"));
    p.with(cx, |w, cx| w.click(("patch-file", 1usize), cx));
    p.click(cx, "code-raw");
    assert!(p.shows(cx, "code-diff"));
    assert!(!p.shows(cx, "patch-diff"));
    p.click(cx, "code-unified");
    assert!(p.shows(cx, "patch-diff"));
}

#[gpui_kit::test]
fn a_comment_goes_to_the_line_of_the_patch_file(cx: &mut TestAppContext) {
    let outer = added("pr.patch", HELD);
    let p = open(cx, "pr.patch", "added", &outer, HELD);
    assert_eq!(p.line(cx, "shop/cart.go", DiffSide::Modified, 5), 7);
    assert_eq!(p.line(cx, "shop/cart.go", DiffSide::Original, 5), 6);
    assert_eq!(p.line(cx, "shop/till.go", DiffSide::Modified, 1), 15);

    let (notes, at) = cx.update(|cx| {
        let view = p.view.read(cx);
        let at = DiffLineRange::new("shop/cart.go", DiffSide::Modified, 5, 5);
        let at = view.inner().unwrap().outer("pr.patch", &at).unwrap();
        (view.notes().clone(), at)
    });
    p.with(cx, |w, cx| {
        notes.update(cx, |n, cx| n.comment_on(&at, &outer, w, cx));
    });
    assert!(p.shows(cx, "code-note-new"), "its box is in the drawn diff");
    p.with(cx, |w, cx| w.input("why", cx));
    let key = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    p.with(cx, |w, cx| w.press(key, cx));
    let calls = p.app.calls(cx);
    let sent = calls.iter().find(|c| c.method == "comment.review").unwrap();
    let c: &Value = &sent.params["comments"][0];
    assert_eq!(
        (&c["path"], &c["side"], &c["line"], &c["quote"]),
        (
            &json!("pr.patch"),
            &json!("new"),
            &json!(7),
            &json!("+\tsum := 2")
        )
    );
    // One on a header line has no line in the drawn diff: it goes over the first file.
    cx.update(|cx| {
        let inner = p.view.read(cx).inner().unwrap();
        let note = |n| {
            let at = DiffLinePosition::new("pr.patch", DiffSide::Modified, n);
            inner.mark(&DiffAnnotation::line("x", at))
        };
        let at = note(6);
        let at = at.position().unwrap();
        assert_eq!((at.side(), at.line()), (DiffSide::Original, 5));
        assert!(note(4).position().is_none());
    });
}

#[gpui_kit::test]
fn a_changed_patch_is_read_whole_and_follows_the_file(cx: &mut TestAppContext) {
    let outer = "diff --git a/pr.patch b/pr.patch\n--- a/pr.patch\n+++ b/pr.patch\n@@ -14,2 +14,2 @@\n -old\n-+was\n++new\n";
    let p = open(cx, "pr.patch", "modified", outer, HELD);
    assert!(p.shows(cx, "patch-diff"));
    assert_eq!(p.line(cx, "shop/cart.go", DiffSide::Modified, 5), 7);

    // Its text is a patch no more.
    let text = "nothing here\n";
    *p.now.borrow_mut() = (
        "diff --git a/pr.patch b/pr.patch\n--- a/pr.patch\n+++ b/pr.patch\n@@ -1 +1 @@\n-x\n+nothing here\n".into(),
        text.into(),
    );
    cx.update(|cx| p.view.update(cx, |v, cx| v.refresh(true, cx)));
    cx.run_until_parked();
    assert!(p.shows(cx, "code-diff"));
    assert!(!p.shows(cx, "code-raw"), "nothing to switch");
}

#[gpui_kit::test]
fn what_cannot_be_drawn_is_shown_as_it_is(cx: &mut TestAppContext) {
    // The same file twice: a comment could not say which one it is on.
    let twice = format!("{HELD}{HELD}");
    let p = open(cx, "pr.patch", "added", &added("pr.patch", &twice), &twice);
    assert!(p.shows(cx, "code-diff"));
    let p = open(
        cx,
        "a.txt",
        "added",
        &added("a.txt", "one\ntwo\n"),
        "one\ntwo\n",
    );
    assert!(p.shows(cx, "code-diff"));
    assert!(!p.shows(cx, "code-raw"));
}

#[gpui_kit::test]
fn a_task_without_a_repository_draws_it_too(cx: &mut TestAppContext) {
    let p = open(cx, "pr.patch", "plain", "", HELD);
    assert!(p.shows(cx, "patch-diff"));
    p.click(cx, "code-raw");
    assert!(p.shows(cx, "code-text"));
    p.click(cx, "code-split");
    assert!(p.shows(cx, "patch-diff"));
}
