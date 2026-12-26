//! Headless tests of the files a task made, in plain sight on its page (Luke 12/23).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use captain_desktop::app::routes::Route;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{SharedString, TestAppContext};
use serde_json::json;

/// `t_b` of a tree that works in `dir` instead of a repository.
fn open(cx: &mut TestAppContext, dir: &Path, no_repo: bool) -> support::TestApp {
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.no_repo = no_repo;
        n.brief = "写一份报告".into();
    }
    let app = support::open(cx, data);
    let root = dir.to_owned();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "code.tree" => {
                        let mut files: Vec<String> = std::fs::read_dir(&root)
                            .unwrap()
                            .map(|e| e.unwrap().file_name().into_string().unwrap())
                            .collect();
                        files.sort();
                        json!({"files": files, "truncated": false})
                    }
                    "code.diff" => json!({"files": [
                        {"path": "README.md", "status": "modified"},
                        {"path": "REPORT.md", "status": "added"},
                        {"path": "lib.rs", "status": "added"},
                    ]}),
                    "code.dir" => {
                        json!({"path": root, "kind": "plain", "taskId": "t_b", "note": null})
                    }
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_b"));
    app
}

#[gpui_kit::test]
fn a_page_it_made_stands_above_the_brief_and_opens_on_a_click(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["REPORT.html", "build.py", "data.csv", "notes.md", "x.log"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    let app = open(cx, dir.path(), true);
    app.window(cx, |w, _| {
        let page = w.find("task-file-0");
        let brief = w.find("detail-brief").bounds();
        assert!(page.bounds().bottom() < brief.top());
        assert!(w.try_find("task-file-finder-0").is_some());
        assert!(w.try_find("task-file-3").is_none());
    });
    let at = |cx: &mut TestAppContext, name: &str| {
        app.window(cx, |w, _| {
            (0..5).find(|i| {
                w.try_find(SharedString::from(format!("task-file-{i}")))
                    .is_some_and(|f| f.label() == Some(name))
            })
        })
    };
    assert_eq!(at(cx, "REPORT.html"), Some(0));
    app.window(cx, |w, cx| w.click("task-file-open", cx));
    let real = dir.path().canonicalize().unwrap();
    // In the app, not in the browser (Luke 12/25).
    let page = real.join("REPORT.html").to_str().unwrap().to_owned();
    let line = None;
    assert_eq!(app.route(cx), Route::Reader { path: page, line });
    assert_eq!(cx.opened_path(), None);
    app.go(cx, Route::task("t_b"));

    // The rest is one click away, and a script never goes to the system.
    let edited = Arc::new(Mutex::new(Vec::new()));
    let seen = edited.clone();
    cx.update(|cx| {
        cx.set_global(OpenWith(Arc::new(move |f| {
            seen.lock().unwrap().push(f.file.clone());
            (String::new(), Tone::Muted)
        })));
    });
    app.window(cx, |w, cx| w.click("task-files-more", cx));
    let script = at(cx, "build.py").expect("listed");
    app.window(cx, |w, cx| {
        w.click(SharedString::from(format!("task-file-{script}")), cx);
    });
    cx.run_until_parked();
    assert_eq!(*edited.lock().unwrap(), [dir.path().join("build.py")]);
    assert_eq!(cx.opened_path(), None);
}

#[gpui_kit::test]
fn a_file_shows_up_while_the_agent_still_works(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = open(cx, dir.path(), true);
    app.window(cx, |w, _| assert!(w.try_find("task-file-0").is_none()));
    std::fs::write(dir.path().join("REPORT.html"), "x").unwrap();
    let mut data = cx.update(|cx| app.store.read(cx).data().clone());
    data.bumps.insert("run".into(), 1);
    app.set_data(cx, data);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-file-0").label(), Some("REPORT.html"));
    });
}

#[gpui_kit::test]
fn a_task_in_a_repository_lists_only_the_report_it_added(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["README.md", "REPORT.md", "lib.rs"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    let app = open(cx, dir.path(), false);
    app.window(cx, |w, cx| w.click("side-details", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-file-0").label(), Some("REPORT.md"));
        assert!(w.try_find("task-file-1").is_none());
    });
    assert!(!app.calls(cx).iter().any(|c| c.method == "code.tree"));
}

/// The same file stood in the column twice, once by its name and once by its title (12/23).
#[gpui_kit::test]
fn a_file_in_the_list_is_not_said_again_among_the_links(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("REPORT.html"), "x").unwrap();
    let app = open(cx, dir.path(), true);
    let root = dir.path().to_owned();
    let made = |id: &str, target: String| {
        json!({"id": id, "kind": "report", "ref": target, "title": id, "state": "final",
            "taskId": "t_b", "createdBy": "user", "createdAt": "2026-12-23T00:00:00.000Z"})
    };
    let inside = root.join("REPORT.html").display().to_string();
    let items = json!({"items": [
        made("af_in", inside),
        made("af_short", "REPORT.html".into()),
        made("af_out", "/elsewhere/REPORT.html".into()),
    ]});
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "code.tree" => json!({"files": ["REPORT.html"], "truncated": false}),
                    "code.dir" => {
                        json!({"path": root, "kind": "plain", "taskId": "t_b", "note": null})
                    }
                    "artifact.list" => items.clone(),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    // The links are read again on news of an artifact.
    let mut data = support::sample();
    data.nodes.iter_mut().for_each(|n| n.no_repo = true);
    data.bumps.insert("task".into(), 1);
    app.set_data(cx, data);
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert!(w.try_find("task-file-0").is_some());
        assert!(w.try_find("link-af_out").is_some());
        assert!(w.try_find("link-af_in").is_none());
        assert!(w.try_find("link-af_short").is_none());
    });
}

/// The tree works in one folder: the page of `t_a` stood as the result of `t_b`.
#[gpui_kit::test]
fn a_file_another_subtask_named_is_not_in_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["index.html", "notes.md", "REPORT.md"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    let app = open(cx, dir.path(), true);
    let root = dir.path().to_owned();
    let made = |id: &str, task: &str, target: &str| json!({"id": id, "kind": "report", "ref": target, "title": id, "state": "final", "taskId": task});
    let items = json!({"items": [
        made("af_1", "t_a", "index.html"),
        // The main task lists what the whole tree made once it is done.
        made("af_2", "t_root", "REPORT.md"),
    ]});
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "code.tree" => json!({"files": ["index.html", "notes.md", "REPORT.md"]}),
                    "code.dir" => json!({"path": root, "kind": "plain", "taskId": "t_b"}),
                    "artifact.list" => items.clone(),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    let listed = |app: &support::TestApp, cx: &mut TestAppContext| {
        support::wait(cx, 3000);
        app.window(cx, |w, _| {
            ["task-file-0", "task-file-1", "task-file-2"].map(|id| {
                w.try_find(id)
                    .and_then(|f| f.label().map(str::to_owned))
                    .unwrap_or_default()
            })
        })
    };
    let mut data = app.store.read_with(cx, |s, _| s.data().clone());
    data.bumps.insert("task".into(), 1);
    app.set_data(cx, data);
    let mut own = listed(&app, cx);
    own.sort();
    assert_eq!(own, ["", "REPORT.md", "notes.md"]);
    app.go(cx, Route::task("t_root"));
    assert!(listed(&app, cx).contains(&"index.html".to_owned()));
}

/// Up to eight pages are kept after someone leaves them. Each went on reading at every change, and
/// the daemon was never done (12/23, ten agents at work).
#[gpui_kit::test]
fn a_page_left_reads_nothing_until_it_is_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = open(cx, dir.path(), false);
    let mut news = 0;
    let mut change = |cx: &mut TestAppContext| {
        news += 1;
        let mut data = app.store.read_with(cx, |s, _| s.data().clone());
        data.bumps.insert("run".into(), news);
        data.bumps.insert("task".into(), news);
        app.set_data(cx, data);
        support::wait(cx, 3000);
        app.calls(cx).len()
    };
    let there = change(cx);
    assert!(change(cx) > there);
    app.go(cx, Route::Settings);
    support::wait(cx, 3000);
    let left = change(cx);
    assert_eq!(change(cx), left);
    app.go(cx, Route::task("t_b"));
    support::wait(cx, 3000);
    let back = app.calls(cx).split_off(left);
    assert!(back.iter().any(|c| c.method == "code.diff"));
}
