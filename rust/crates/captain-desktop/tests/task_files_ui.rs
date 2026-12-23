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
    assert_eq!(cx.opened_path(), Some(real.join("REPORT.html")));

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
    assert_eq!(cx.opened_path(), Some(real.join("REPORT.html")));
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
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-file-0").label(), Some("REPORT.md"));
        assert!(w.try_find("task-file-1").is_none());
    });
    assert!(!app.calls(cx).iter().any(|c| c.method == "code.tree"));
}
