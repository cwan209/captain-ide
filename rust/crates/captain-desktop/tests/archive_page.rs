//! Headless tests of the archive page in the real frame on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::store::Changed;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use serde_json::json;

fn daemon(method: &str, params: &serde_json::Value) -> serde_json::Value {
    let at = "2026-12-19T00:00:00Z";
    match method {
        "task.tree" if params["includeArchived"] == true => json!({"nodes": [
            {"id": "t_live", "title": "还在做", "displayState": "running"},
            {"id": "t_old", "title": "旧任务", "displayState": "done", "archivedAt": at,
             "badges": {"costUsd": 0.41}},
            {"id": "t_kid", "title": "旧子任务", "parentId": "t_old", "displayState": "done", "archivedAt": at},
        ], "deps": []}),
        "task.delete" => would_go(&[]),
        _ => json!({}),
    }
}

/// A delete's answer, checked against the protocol: a made-up shape here once hid that the page
/// read the wrong one.
fn would_go(dirty: &[&str]) -> serde_json::Value {
    let v = json!({"tasks": 2, "runs": 1, "bytesFreed": 0, "dirtyWorktrees": dirty,
        "unmergedBranches": ["b"], "openPrs": [], "repo": "/w/captain-ide"});
    let api = captain_protocol::Api::get().unwrap();
    api.check_result("task.delete", &v).unwrap();
    v
}

fn settle(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

/// The question is gone once it has folded away.
fn folded(app: &support::TestApp, cx: &mut TestAppContext) {
    app.window(cx, |_, _| ());
    settle(cx);
    app.window(cx, |w, _| assert!(w.try_find("armed-t_old").is_none()));
}

#[gpui_kit::test]
fn restore_and_two_step_delete(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, p| Ok(daemon(m, p))));
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, _| {
        assert!(w.find_by_label("旧任务").visible());
        assert!(w.try_find_by_label("还在做").is_none());
        let meta = w
            .find("archived-meta-t_old")
            .label()
            .unwrap_or("")
            .to_owned();
        assert!(meta.ends_with(" · 2 个任务 · $0.41"), "{meta}");
    });
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |w, _| {
        let armed = w.find("armed-t_old").label().unwrap_or_default().to_owned();
        assert_eq!(
            armed,
            "会删掉 2 个任务（仓库 captain-ide）、1 次运行和它们的日志；注意：1 个分支未合并。删了不能恢复。"
        );
    });
    let deletes = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.calls(cx)
            .into_iter()
            .filter(|c| c.method == "task.delete")
            .collect::<Vec<_>>()
    };
    let first = deletes(&app, cx);
    assert_eq!(first.len(), 1);
    assert!(first[0].dry_run && !first[0].confirmed);
    // The delete button again takes the question back; it never deletes.
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    folded(&app, cx);
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |_, _| ());
    settle(cx);
    app.window(cx, |w, cx| w.click("delete-keep", cx));
    folded(&app, cx);
    assert!(deletes(&app, cx).iter().all(|c| c.dry_run));
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |_, _| ());
    settle(cx);
    app.window(cx, |w, cx| w.click("delete-confirm", cx));
    let both = deletes(&app, cx);
    assert_eq!(both.len(), 4);
    assert!(both[3].confirmed && !both[3].dry_run);
    assert_eq!(
        both[3].params,
        json!({"id": "t_old"}),
        "never forced unasked"
    );
    app.window(cx, |w, _| {
        assert_eq!(w.find("strip-words").label(), Some("已彻底删除「旧任务」"));
    });
    app.window(cx, |w, cx| w.double_click("restore-t_old", cx));
    let restored: Vec<_> = app
        .calls(cx)
        .into_iter()
        .filter(|c| c.method == "task.unarchive")
        .collect();
    assert_eq!(restored.len(), 1, "a double click is one press");
    assert_eq!(restored[0].params["id"], "t_old");
    // One press takes the restore back.
    app.window(cx, |w, cx| {
        assert_eq!(w.find("strip").label(), Some("已恢复「旧任务」"));
        w.click("strip-undo", cx);
    });
    let last = app
        .calls(cx)
        .into_iter()
        .rfind(|c| c.method == "task.archive");
    assert_eq!(last.unwrap().params["id"], "t_old");
}

/// Exploratory V7: the changes of a deleted subtask ship with its parent, so the page says so.
#[gpui_kit::test]
fn a_delete_that_leaves_changes_behind_says_so(cx: &mut TestAppContext) {
    let undo = "git -C /h/.captain/worktrees/t_a revert --no-edit -m 1 0a1b2c3d4e5f";
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, p| {
                let mut v = daemon(m, p);
                if m == "task.delete" {
                    v["stillShips"] = json!({"taskId": "t_a", "title": "登录",
                        "branch": "captain/t_a", "undo": undo});
                }
                Ok(v)
            });
        });
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |_, _| ());
    settle(cx);
    app.window(cx, |w, cx| {
        assert!(w.try_find("ships-undo").is_none(), "only asked so far");
        w.click("delete-confirm", cx);
    });
    app.window(cx, |w, _| {
        assert_eq!(w.find("ships-undo").label(), Some(undo));
        assert_eq!(w.find("strip-words").label(), Some("已彻底删除「旧任务」"));
    });
}

/// Y27: the confirm button once took the delete button's place, so a double click deleted for good.
#[gpui_kit::test]
fn a_double_click_on_delete_only_asks(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 700.);
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, p| Ok(daemon(m, p))));
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, cx| w.double_click("delete-t_old", cx));
    app.window(cx, |_, _| ());
    settle(cx);
    app.window(cx, |w, _| {
        assert!(w.find("armed-t_old").visible(), "the question stays");
        // Wherever the list moves to, a press on a row's own buttons cannot hit this one.
        let confirm = w.find("delete-confirm").bounds();
        assert!(confirm.right() < w.find("restore-t_old").bounds().left());
    });
    let deletes = app.calls(cx).into_iter();
    let deletes: Vec<_> = deletes.filter(|c| c.method == "task.delete").collect();
    assert_eq!(deletes.len(), 1);
    assert!(deletes[0].dry_run && !deletes[0].confirmed);
}

#[gpui_kit::test]
fn a_delete_names_the_uncommitted_files_before_they_go(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            let mut previewed = false;
            s.answer_with(move |m, p| {
                if m != "task.delete" || p["force"] == true {
                    return Ok(daemon(m, p));
                }
                if !std::mem::replace(&mut previewed, true) {
                    return Ok(would_go(&["/h/worktrees/t_kid"]));
                }
                Err(
                    CaptainError::new(ErrorCode::Forbidden, "1 worktree(s) …").with_data(
                        json!({"dirtyWorktrees": [{"taskId": "t_kid", "title": "旧子任务",
                        "path": "/h/worktrees/t_kid", "files": ["README.md"]}]}),
                    ),
                )
            });
        });
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |w, cx| {
        let armed = w.find("armed-t_old").label().unwrap_or_default().to_owned();
        assert!(armed.contains("1 个任务有没提交的改动"), "{armed}");
        w.render_frame(cx);
    });
    settle(cx);
    app.window(cx, |w, cx| w.click("delete-confirm", cx));
    app.window(cx, |w, cx| {
        assert_eq!(
            w.find("leftovers-t_kid").label(),
            Some("旧子任务: README.md")
        );
        assert!(w.try_find("archive-notice").is_none());
        assert!(w.try_find("leftovers-look").is_none(), "it has no page");
        w.click("leftovers-discard", cx);
    });
    let last = app
        .calls(cx)
        .into_iter()
        .rfind(|c| c.method == "task.delete");
    let last = last.unwrap();
    assert_eq!(last.params, json!({"id": "t_old", "force": true}));
    assert!(last.confirmed);
    app.window(cx, |w, _| {
        assert_eq!(w.find("strip-words").label(), Some("已彻底删除「旧任务」"));
    });
}

#[gpui_kit::test]
fn changes_that_keep_coming_read_the_archive_now_and_then(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, p| Ok(daemon(m, p))));
    });
    app.go(cx, Route::Archive);
    app.window(cx, |_, _| ());
    support::wait(cx, 4000);
    let reads = |cx: &mut TestAppContext| {
        let calls = app.calls(cx).into_iter();
        calls
            .filter(|c| c.method == "task.tree" && c.params["includeArchived"] == true)
            .count()
    };
    let before = reads(cx);
    let change = |cx: &mut TestAppContext| {
        cx.update(|cx| app.store.update(cx, |_, cx| cx.emit(Changed)));
        support::wait(cx, 100);
    };
    change(cx);
    assert_eq!(reads(cx) - before, 1, "the first change shows at once");
    for _ in 0..10 {
        change(cx);
    }
    assert_eq!(reads(cx) - before, 1, "the rest wait");
    support::wait(cx, 4000);
    assert_eq!(reads(cx) - before, 2, "and the last one is not lost");
}

#[gpui_kit::test]
fn a_long_archive_shows_a_hundred_at_a_time(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|m, _| {
                let one = |n: i32| {
                    json!({"id": format!("t_{n}"), "title": format!("旧任务 {n}"),
                        "displayState": "done", "archivedAt": "2026-12-19T00:00:00Z"})
                };
                Ok(match m {
                    "task.tree" => {
                        json!({"nodes": (0..150).map(one).collect::<Vec<_>>(), "deps": []})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, _| {
        assert!(w.try_find("archived-t_99").is_some());
        assert!(w.try_find("archived-t_100").is_none());
    });
    app.window(cx, |w, cx| {
        let down = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-20_000.));
        w.scroll("archived-t_0", gpui_kit::ScrollDelta::Pixels(down), cx);
    });
    app.window(cx, |w, cx| w.click("archive-more", cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("archived-t_149").is_some());
        assert!(w.try_find("archive-more").is_none());
    });
}
