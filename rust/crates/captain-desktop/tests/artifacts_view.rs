//! Headless tests of the artifacts page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const W1: &str = "w_00000000000000000000000000000001";

fn art(n: u8, task: &str, kind: &str, r: &str, title: &str) -> Value {
    json!({"id": format!("af_{n:032x}"), "taskId": task, "kind": kind, "ref": r, "title": title,
        "state": "final", "createdBy": "captain", "createdAt": "2026-12-20T00:00:00Z"})
}

#[gpui_kit::test]
fn the_outputs_shelf_leaves_wiki_pages_to_the_knowledge_shelf(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(1, "t_a", "pr", "https://github.com/o/r/pull/7", "加重试"),
                        art(2, "t_b", "wiki", W1, "测试约定"),
                    ]}),
                    "wiki.list" => json!({"items": []}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, _| {
        assert_eq!(w.find("artifact-Pull request-0").label(), Some("加重试"));
        assert!(w.try_find("artifact-Wiki-0").is_none());
        assert!(w.try_find("library-outputs").is_some());
    });
    let calls = app.calls(cx);
    assert_eq!(calls[0].method, "artifact.list");
    // The other shelf is one click away, and back.
    app.window(cx, |w, cx| w.click("library-knowledge", cx));
    assert_eq!(app.route(cx), Route::Wiki { slug: None });
    app.window(cx, |w, cx| support::click_label(w, "成品", cx));
    assert_eq!(app.route(cx), Route::Artifacts);
}

#[gpui_kit::test]
fn a_relative_path_opens_in_the_folder_its_task_works_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/run.log"), "x").unwrap();
    std::fs::write(dir.path().join("docs/report.md"), "x").unwrap();
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let app = support::open(cx, support::sample());
    let (root, seen) = (dir.path().to_owned(), opened.clone());
    cx.update(|cx| {
        cx.set_global(OpenWith(std::sync::Arc::new(move |f| {
            seen.lock().unwrap().push(f.file.clone());
            (String::new(), Tone::Muted)
        })));
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, p| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(1, "t_b", "report", "docs/run.log", "日志"),
                        art(2, "t_b", "report", "docs/gone.md", "没了"),
                        art(3, "t_b", "report", "docs/report.md", "报告"),
                    ]}),
                    "wiki.list" => json!({"items": []}),
                    "code.dir" => {
                        assert_eq!(p["taskId"], "t_b");
                        json!({"path": root, "kind": "worktree", "taskId": "t_b", "note": null})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, cx| {
        w.click("artifact-计划、报告和文件-0", cx);
    });
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), [dir.path().join("docs/run.log")]);
    app.window(cx, |w, _| {
        assert!(w.try_find("artifact-not-opened").is_none());
    });

    app.window(cx, |w, cx| {
        w.click("artifact-计划、报告和文件-1", cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let said = w.find("artifact-not-opened").label().map(str::to_owned);
        assert_eq!(said.as_deref(), Some("找不到文件 docs/gone.md"));
    });
    // A Markdown file is read here, not in the editor.
    app.window(cx, |w, cx| {
        w.click("artifact-计划、报告和文件-2", cx);
    });
    cx.run_until_parked();
    let path = dir.path().join("docs/report.md");
    let path = path.to_str().unwrap().to_owned();
    assert_eq!(app.route(cx), Route::Reader { path, line: None });
    assert_eq!(opened.lock().unwrap().len(), 1);
    // The notice was about that click: gone when the person comes back.
    app.go(cx, Route::Home);
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, _| {
        assert!(w.try_find("artifact-not-opened").is_none());
    });
}

#[gpui_kit::test]
fn the_task_page_forgets_a_missing_file_once_left(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(1, "t_root", "report", "docs/gone.md", "没了"),
                    ]}),
                    "code.dir" => json!({"path": "/nowhere", "kind": "plain"}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, cx| {
        w.click("link-af_00000000000000000000000000000001", cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let said = w.find("task-notice").label().map(str::to_owned);
        assert_eq!(said.as_deref(), Some("找不到文件 docs/gone.md"));
    });
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, _| assert!(w.try_find("task-notice").is_none()));
}

#[gpui_kit::test]
fn a_page_opens_in_the_browser_but_never_a_script_that_looks_like_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("report.html"), "x").unwrap();
    std::fs::write(dir.path().join("run.command"), "x").unwrap();
    std::os::unix::fs::symlink(dir.path().join("run.command"), dir.path().join("fake.html"))
        .unwrap();
    let edited = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let app = support::open(cx, support::sample());
    let (root, seen) = (dir.path().to_owned(), edited.clone());
    cx.update(|cx| {
        cx.set_global(OpenWith(std::sync::Arc::new(move |f| {
            seen.lock().unwrap().push(f.file.clone());
            (String::new(), Tone::Muted)
        })));
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(1, "t_b", "report", "report.html", "报告"),
                        art(2, "t_b", "report", "fake.html", "假的"),
                    ]}),
                    "wiki.list" => json!({"items": []}),
                    "code.dir" => {
                        json!({"path": root, "kind": "plain", "taskId": "t_b", "note": null})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    let page = dir.path().canonicalize().unwrap().join("report.html");
    for row in ["artifact-计划、报告和文件-0", "artifact-计划、报告和文件-1"] {
        app.window(cx, |w, cx| w.click(row, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path().as_ref(), Some(&page));
    }
    assert_eq!(*edited.lock().unwrap(), [dir.path().join("fake.html")]);
}
