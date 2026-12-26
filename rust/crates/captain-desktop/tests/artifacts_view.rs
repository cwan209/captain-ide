//! Headless tests of the artifacts page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, point, px};
use serde_json::{Value, json};

fn art(n: u8, task: &str, kind: &str, r: &str, title: &str) -> Value {
    json!({"id": format!("af_{n:032x}"), "taskId": task, "kind": kind, "ref": r, "title": title,
        "state": "final", "createdBy": "captain", "createdAt": format!("2026-12-2{n}T00:00:00Z")})
}

fn open(cx: &mut TestAppContext, items: Vec<Value>) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "artifact.list" => json!({"items": items}),
                    "wiki.list" => json!({"items": []}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    app
}

#[gpui_kit::test]
fn the_outputs_shelf_leaves_wiki_pages_to_the_knowledge_shelf(cx: &mut TestAppContext) {
    let app = open(
        cx,
        vec![
            art(
                1,
                "t_a",
                "pr",
                "https://github.com/o/r/pull/7",
                "加重试的 PR",
            ),
            art(2, "t_b", "wiki", "w_1", "测试约定"),
        ],
    );
    app.window(cx, |w, _| {
        assert_eq!(w.find(("output-row", 0usize)).label(), Some("加重试的 PR"));
        assert!(w.try_find(("output-row", 1usize)).is_none());
        assert_eq!(w.find("output-task").label(), Some("加重试"));
    });
    // The other shelf is one click away, and back.
    app.window(cx, |w, cx| support::click_label(w, "知识", cx));
    assert_eq!(app.route(cx), Route::Wiki { slug: None });
    app.window(cx, |w, cx| support::click_label(w, "成品", cx));
    assert_eq!(app.route(cx), Route::Artifacts);
    app.window(cx, |w, cx| w.click("output-task", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
}

#[gpui_kit::test]
fn a_file_is_read_in_place_and_a_missing_one_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let there = dir.path().join("week.md");
    std::fs::write(&there, "这周合了 31 个 PR").unwrap();
    let gone = dir.path().join("gone.md");
    let app = open(
        cx,
        vec![
            art(2, "t_a", "report", &there.to_string_lossy(), "周报"),
            art(1, "t_b", "report", &gone.to_string_lossy(), "旧周报"),
        ],
    );
    // The newest is open.
    app.window(cx, |w, _| {
        assert_eq!(w.find("article-title").label(), Some("周报"));
        assert!(w.try_find("output-note").is_none());
        assert!(w.try_find("output-open").is_some());
    });
    app.window(cx, |w, cx| w.click(("output-row", 1usize), cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("output-note").label(), Some("文件已经不在了。"));
    });
    // A search over titles and tasks narrows the list and leaves the open one alone.
    app.window(cx, |w, cx| {
        w.click("library-search", cx);
        w.input("加重试", cx);
    });
    app.window(cx, |w, _| {
        assert_eq!(w.find(("output-row", 0usize)).label(), Some("周报"));
        assert!(w.try_find(("output-row", 1usize)).is_none());
        assert_eq!(w.find("article-title").label(), Some("旧周报"));
    });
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
                        art(3, "t_b", "report", "docs/run.log", "日志"),
                        art(2, "t_b", "report", "docs/report.md", "报告"),
                        art(1, "t_b", "report", "docs/gone.md", "没了"),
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
    // It is read here from that folder, and the button opens it from there.
    app.window(cx, |w, cx| {
        assert!(w.try_find("output-note").is_none());
        w.click("output-open", cx);
    });
    cx.run_until_parked();
    assert_eq!(*opened.lock().unwrap(), [dir.path().join("docs/run.log")]);
    // A Markdown file opens as a page of its own, not in the editor.
    app.window(cx, |w, cx| {
        assert!(w.try_find("output-not-opened").is_none());
        w.click(("output-row", 1usize), cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, cx| w.click("output-open", cx));
    cx.run_until_parked();
    let path = dir.path().join("docs/report.md");
    let path = path.to_str().unwrap().to_owned();
    assert_eq!(app.route(cx), Route::Reader { path, line: None });
    assert_eq!(opened.lock().unwrap().len(), 1);
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, cx| w.click(("output-row", 2usize), cx));
    cx.run_until_parked();
    app.window(cx, |w, cx| {
        assert_eq!(w.find("output-note").label(), Some("文件已经不在了。"));
        w.click("output-open", cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let said = w.find("output-not-opened").label().map(str::to_owned);
        assert_eq!(said.as_deref(), Some("找不到文件 docs/gone.md"));
    });
    // The notice was about that click: gone when the person comes back.
    app.go(cx, Route::Home);
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, _| {
        assert!(w.try_find("output-not-opened").is_none());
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
fn a_page_opens_in_the_app_but_never_a_script_that_looks_like_one(cx: &mut TestAppContext) {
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
                        art(2, "t_b", "report", "report.html", "报告"),
                        art(1, "t_b", "report", "fake.html", "假的"),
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
    // The newest is on top: the page, then the script.
    for row in [0usize, 1] {
        app.go(cx, Route::Artifacts);
        app.window(cx, |w, cx| w.click(("output-row", row), cx));
        app.window(cx, |w, cx| w.click("output-open", cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_path(), None);
        if row == 0 {
            let path = page.to_str().unwrap().to_owned();
            assert_eq!(app.route(cx), Route::Reader { path, line: None });
        } else {
            assert_eq!(app.route(cx), Route::Artifacts);
        }
    }
    assert_eq!(*edited.lock().unwrap(), [dir.path().join("fake.html")]);
}

/// Clicks the link that is all of its paragraph.
fn click_link(app: &support::TestApp, words: &str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| {
        let all = texts(w);
        let line = all.iter().find(|t| t.text() == words).expect("the link");
        let at = line.bounds().origin + point(px(6.), px(8.));
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_report_opens_web_pages_and_the_files_beside_it_and_nothing_else(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("report.md");
    let text = "[run](x-run:me)\n\n[web](https://a.b/c)\n\n[more](data.md#part)\n\n\
        ![chart](https://a.b/chart.png)\n";
    std::fs::write(&report, text).unwrap();
    std::fs::write(dir.path().join("data.md"), "x").unwrap();
    let app = open(
        cx,
        vec![art(1, "t_a", "report", &report.to_string_lossy(), "报告")],
    );
    click_link(&app, "run", cx);
    assert_eq!(cx.opened_url(), None);
    app.window(cx, |w, _| {
        let said = w.find("strip-words").label().map(str::to_owned);
        assert!(said.is_some_and(|s| s.contains("x-run:me")));
    });
    click_link(&app, "web", cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.b/c"));
    // A picture on the web is a link: reading a report tells nobody.
    app.window(cx, |w, _| {
        assert!(texts(w).iter().any(|t| t.text().contains("chart")));
    });
    click_link(&app, "more", cx);
    let path = dir.path().join("data.md").to_str().unwrap().to_owned();
    assert_eq!(app.route(cx), Route::Reader { path, line: None });
}

/// "The file is no longer there", of a report that was on the branch (exploratory HS195).
#[gpui_kit::test]
fn what_an_archived_task_made_is_read_from_its_branch(cx: &mut TestAppContext) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("old.md"), "an older one").unwrap();
    let (root, asked) = (repo.path().to_owned(), std::sync::Arc::default());
    let seen: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = std::sync::Arc::clone(&asked);
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, p| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(2, "t_gone", "report", "old.md", "报告"),
                        art(1, "t_gone", "evidence", "/h/worktrees/t_gone/shot.png", "截图"),
                    ]}),
                    "task.tree" => json!({"nodes": [
                        {"id": "t_gone", "title": "写报告", "archivedAt": "2026-12-22T00:00:00Z"},
                    ]}),
                    "code.dir" => json!({"path": root, "kind": "repo", "taskId": "t_gone",
                        "note": "its worktree was cleaned up"}),
                    "code.read" => {
                        seen.lock().unwrap().push(p["path"].clone());
                        let text = (p["path"] == "old.md").then_some("the newest");
                        json!({"content": text})
                    }
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    cx.run_until_parked();
    app.window(cx, |w, cx| {
        assert!(w.try_find("output-note").is_none());
        // The checkout has an older one, which the button would open.
        assert!(w.try_find("output-open").is_none());
        assert_eq!(w.find("output-task").label(), Some("写报告（已归档）"));
        w.click(("output-row", 1usize), cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let said = w.find("output-note").label().map(str::to_owned);
        assert!(said.unwrap().contains("在它的分支上"));
    });
    assert_eq!(*asked.lock().unwrap(), ["old.md", "shot.png"]);
}
