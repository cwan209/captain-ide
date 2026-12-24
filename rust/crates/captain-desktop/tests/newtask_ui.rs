//! Headless tests of the new-task page: one description, plan first or not, handed to Captain.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn sent(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<(String, Value)> {
    app.calls(cx)
        .into_iter()
        // The tray beside Home reads the PRs, the sidebar how many lessons wait.
        .filter(|c| !["artifact.list", "lesson.list"].contains(&c.method.as_str()))
        .map(|c| (c.method, c.params))
        .collect()
}

#[gpui_kit::test]
fn plan_first_is_the_default_and_captain_gets_the_words(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NewTask);
    // The box has the keys already: no click first.
    app.window(cx, |w, cx| w.input("给 budget 加导出 CSV", cx));
    app.window(cx, |w, cx| w.click("new-task-submit", cx));
    // The panel takes the message as Home is drawn.
    app.window(cx, |_, _| {});
    assert_eq!(app.route(cx), Route::Home);
    assert_eq!(
        sent(&app, cx),
        [(
            "captain.send".to_owned(),
            json!({"text": "新任务，先做计划：\n\n给 budget 加导出 CSV"})
        )]
    );
    // Back on the page, the sent words are gone.
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.click("new-task-submit", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("new-task-empty").label(), Some("先写要做什么"));
    });
    assert_eq!(sent(&app, cx).len(), 1);
}

#[gpui_kit::test]
fn the_box_has_the_keys_on_every_visit(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    for (n, words) in ["第一个", "第二个"].into_iter().enumerate() {
        app.go(cx, Route::NewTask);
        app.window(cx, |w, cx| w.input(words, cx));
        app.window(cx, |w, cx| w.press("secondary-enter", cx));
        app.window(cx, |_, _| {});
        let sent = sent(&app, cx);
        assert_eq!(sent.len(), n + 1, "{words}");
        assert!(sent[n].1["text"].as_str().unwrap().ends_with(words));
    }
}

#[gpui_kit::test]
fn without_a_plan_and_from_the_keyboard(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.click("new-task-plan", cx));
    app.window(cx, |w, cx| {
        w.click("new-task-description", cx);
        w.input("改 README", cx);
        w.press("secondary-enter", cx);
    });
    app.window(cx, |_, _| {});
    assert_eq!(app.route(cx), Route::Home);
    assert_eq!(
        sent(&app, cx),
        [(
            "captain.send".to_owned(),
            json!({"text": "新任务，直接跑：\n\n改 README"})
        )]
    );
}

/// Quitting the app lost a half-written task (12/22).
#[gpui_kit::test]
fn a_half_written_task_waits_for_the_next_start(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("desktop-new-task-draft.json");
    std::fs::write(&file, json!({"text": "清理旧分支\n"}).to_string()).unwrap();
    cx.update(|cx| captain_desktop::ui::draft::install(home.path(), cx));
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.input("只删合并过的", cx));
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(kept["text"], "清理旧分支\n只删合并过的");
    app.window(cx, |w, cx| w.click("new-task-submit", cx));
    app.window(cx, |_, _| {});
    let text = sent(&app, cx)[0].1["text"].as_str().unwrap().to_owned();
    assert!(text.ends_with("清理旧分支\n只删合并过的"), "{text}");
    assert!(!file.exists(), "sent: nothing is kept");
}

#[gpui_kit::test]
fn a_pasted_picture_goes_with_the_words(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NewTask);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(8, 8)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png.into_inner());
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&picture)));
    app.window(cx, |w, cx| {
        w.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-image-0").label(), Some("图片 image"));
    });
    // A picture alone does not say what to do.
    app.window(cx, |w, cx| w.click("new-task-submit", cx));
    assert!(sent(&app, cx).is_empty());
    app.window(cx, |w, cx| {
        assert!(w.try_find("new-task-empty").is_some());
        w.click("new-task-description", cx);
        w.input("照这个改", cx);
        w.press("secondary-enter", cx);
    });
    app.window(cx, |_, _| {});
    let text = sent(&app, cx)[0].1["text"].as_str().unwrap().to_owned();
    assert!(
        text.starts_with("新任务，先做计划：\n\n照这个改\n\n![image]("),
        "{text}"
    );
    app.go(cx, Route::NewTask);
    app.window(cx, |w, _| assert!(w.try_find("captain-image-0").is_none()));
}

fn connected(app: &support::TestApp, cx: &mut TestAppContext, on: bool) {
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            let mut d = s.data().clone();
            d.connected = on;
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
}

/// The words went to Captain's box and joined the message half written there (12/23).
#[gpui_kit::test]
fn with_no_daemon_the_words_stay_on_the_page(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    connected(&app, cx, false);
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.input("清理旧分支", cx));
    app.window(cx, |w, cx| w.press("secondary-enter", cx));
    assert_eq!(app.route(cx), Route::NewTask);
    assert!(sent(&app, cx).is_empty());
    app.window(cx, |w, _| assert!(w.try_find("new-task-offline").is_some()));
    connected(&app, cx, true);
    app.window(cx, |w, _| assert!(w.try_find("new-task-offline").is_none()));
    app.window(cx, |w, cx| w.press("secondary-enter", cx));
    app.window(cx, |_, _| {});
    let text = sent(&app, cx)[0].1["text"].as_str().unwrap().to_owned();
    assert!(text.ends_with("清理旧分支"), "{text}");
}

/// The first ⌘↵ goes Home, where Captain's box has the keys: the second sent its draft (12/23).
#[gpui_kit::test]
fn handing_over_twice_leaves_the_draft_in_captains_box(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.input("想到一半", cx);
    });
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.input("清理旧分支", cx));
    app.window(cx, |w, cx| w.press("secondary-enter", cx));
    app.window(cx, |_, _| {});
    app.window(cx, |w, cx| w.press("secondary-enter", cx));
    cx.run_until_parked();
    let sent = sent(&app, cx);
    let texts = sent.iter().filter_map(|(_, p)| p["text"].as_str());
    assert_eq!(
        texts.collect::<Vec<_>>(),
        ["新任务，先做计划：\n\n清理旧分支"]
    );
    // A plain Enter still sends it.
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    let last = self::sent(&app, cx).pop().unwrap();
    assert_eq!(last.1["text"], "想到一半");
}

/// Started again, the page kept the words but wanted a plan again.
#[gpui_kit::test]
fn no_plan_first_waits_with_the_words(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("desktop-new-task-draft.json");
    std::fs::write(
        &file,
        json!({"text": "清理旧分支", "noPlan": true}).to_string(),
    )
    .unwrap();
    cx.update(|cx| captain_desktop::ui::draft::install(home.path(), cx));
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NewTask);
    let kept =
        || -> Value { serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap() };
    let tick = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.click("new-task-plan", cx));
        app.window(cx, |_, _| {});
    };
    tick(cx);
    assert_eq!(kept(), json!({"text": "清理旧分支"}));
    tick(cx);
    assert_eq!(kept(), json!({"text": "清理旧分支", "noPlan": true}));
    app.window(cx, |w, cx| w.click("new-task-submit", cx));
    app.window(cx, |_, _| {});
    let text = sent(&app, cx)[0].1["text"].as_str().unwrap().to_owned();
    assert!(!text.contains("先做计划"), "{text}");
}
