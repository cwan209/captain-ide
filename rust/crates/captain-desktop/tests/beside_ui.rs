//! Headless tests of a file beside Captain's chat: a link clicked there leaves the chat where it is,
//! the cards make room, and a narrow window shows one at a time.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_desktop::app::routes::Route;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use captain_desktop::views::home::beside;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, ScrollDelta, TestAppContext, point, px, size};
use serde_json::json;

/// Home with a message of Captain's that is nothing but a link to `file`.
fn open(cx: &mut TestAppContext, file: &Path, width: f32) -> support::TestApp {
    let app = support::open_wide(cx, support::sample(), width);
    say(&app, &format!("[the report](<{}>)", file.display()), cx);
    app
}

fn say(app: &support::TestApp, text: &str, cx: &mut TestAppContext) {
    let page = json!({"nextCursor": null, "items": [
        {"id": "m_1", "runId": "r_1", "turnId": "t_1", "origin": "user", "kind": "assistant_text",
            "body": text, "ok": null, "createdAt": "2026-12-22T00:00:00Z"}
    ]});
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    json!({})
                })
            });
            let mut d = s.data().clone();
            *d.bumps.entry("captain".into()).or_default() += 1;
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
}

/// Clicks the words of a link that are all of their paragraph.
fn click_words(app: &support::TestApp, words: &str, cx: &mut TestAppContext) {
    app.window(cx, |_, _| ());
    app.window(cx, |w, cx| {
        let all = texts(w);
        let line = all.iter().find(|t| t.text() == words).expect("the link");
        let at = line.bounds().origin + point(px(6.), px(8.));
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    });
    settle(app, cx);
}

/// The page is measured in one frame and laid out for it in the next.
fn settle(app: &support::TestApp, cx: &mut TestAppContext) {
    for _ in 0..3 {
        app.window(cx, |_, _| ());
    }
}

fn has(app: &support::TestApp, id: &'static str, cx: &mut TestAppContext) -> bool {
    app.window(cx, |w, _| w.try_find(id).is_some())
}

fn typed(app: &support::TestApp, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.input("abc", cx));
}

/// Whether what was typed is in the message box: Enter sends it.
fn sends(app: &support::TestApp, cx: &mut TestAppContext) -> bool {
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    let calls = app.calls(cx);
    calls.iter().any(|c| c.params["text"] == "abc")
}

#[gpui_kit::test]
fn a_file_opens_beside_the_chat_and_goes_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
    std::fs::write(&a, "[other](b.md)\n").unwrap();
    std::fs::write(&b, "second\n").unwrap();
    let app = open(cx, &a, 1280.);
    assert!(has(&app, "tray", cx));

    click_words(&app, "the report", cx);
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        assert_eq!(w.find("beside-name").label(), Some("a.md"));
        let (chat, file) = (w.find("captain-input").bounds(), w.find("beside").bounds());
        assert!(chat.right() <= file.left(), "{chat:?} {file:?}");
        // Half of what the sidebar leaves of 1280.
        let (chat, file) = (chat.size.width, file.size.width);
        assert!(
            chat > px(400.) && file > px(480.) && file < px(530.),
            "{file}"
        );
        // The cards made room.
        assert!(w.try_find("tray").is_none());
        assert_eq!(w.find("needs-you").label(), Some("等你处理 1"));
    });
    // The keys stay with the message being written.
    typed(&app, cx);
    assert!(sends(&app, cx));

    // A link in the file opens in the same place.
    click_words(&app, "other", cx);
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        assert_eq!(w.find("beside-name").label(), Some("b.md"));
    });

    // Another page and back: it is still there.
    app.go(cx, Route::Archive);
    app.go(cx, Route::Home);
    assert!(has(&app, "beside", cx) && !has(&app, "tray", cx));

    app.window(cx, |w, cx| w.click("beside-close", cx));
    settle(&app, cx);
    assert!(!has(&app, "beside", cx) && has(&app, "tray", cx));
}

#[gpui_kit::test]
fn the_cards_lie_over_the_file_when_asked_for(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "words\n").unwrap();
    let app = open(cx, &file, 1280.);
    click_words(&app, "the report", cx);
    let was = app.window(cx, |w, _| w.find("captain-input").bounds());
    app.window(cx, |w, cx| w.click("needs-you", cx));
    settle(&app, cx);
    app.window(cx, |w, _| {
        assert!(w.try_find("tray").is_some());
        assert_eq!(w.find("captain-input").bounds(), was);
    });
    // Closed by the person, they do not come back with the end of the file.
    app.window(cx, |w, cx| w.click("tray-close", cx));
    app.window(cx, |w, cx| w.click("beside-close", cx));
    settle(&app, cx);
    assert!(!has(&app, "tray", cx));
}

#[gpui_kit::test]
fn a_wide_window_keeps_the_cards_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "words\n").unwrap();
    let app = open(cx, &file, 1920.);
    click_words(&app, "the report", cx);
    app.window(cx, |w, _| {
        let (file, tray) = (w.find("beside").bounds(), w.find("tray").bounds());
        assert!(file.right() <= tray.left(), "{file:?} {tray:?}");
    });
}

#[gpui_kit::test]
fn a_narrow_window_shows_the_file_then_the_chat_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "words\n").unwrap();
    let app = open(cx, &file, 900.);
    click_words(&app, "the report", cx);
    assert!(has(&app, "beside", cx) && !has(&app, "captain-input", cx));
    app.window(cx, |w, cx| w.press("escape", cx));
    settle(&app, cx);
    assert!(!has(&app, "beside", cx) && has(&app, "captain-input", cx));
    typed(&app, cx);
    assert!(sends(&app, cx));
}

#[gpui_kit::test]
fn esc_closes_the_file_from_the_message_box(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "words\n").unwrap();
    let app = open(cx, &file, 1280.);
    click_words(&app, "the report", cx);
    typed(&app, cx);
    app.window(cx, |w, cx| w.press("escape", cx));
    settle(&app, cx);
    assert!(!has(&app, "beside", cx));
    assert!(sends(&app, cx));
}

fn resize(app: &support::TestApp, width: f32, cx: &mut TestAppContext) {
    cx.simulate_window_resize(app.handle.into(), size(px(width), px(820.)));
    cx.run_until_parked();
    settle(app, cx);
}

#[gpui_kit::test]
fn the_edge_drags_and_a_smaller_window_keeps_both_usable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "words\n").unwrap();
    let app = open(cx, &file, 1440.);
    click_words(&app, "the report", cx);
    typed(&app, cx);
    // Half of what the sidebar leaves of 1440, the cards' column included.
    let half = app.window(cx, |w, _| w.find("beside").bounds().size.width);
    assert!(half > px(570.) && half < px(600.), "{half}");
    let edge = app.window(cx, |w, _| w.find("beside").bounds().origin) + point(px(0.), px(300.));
    let left = Some(MouseButton::Left);
    app.window(cx, |w, cx| w.pointer_down(edge, MouseButton::Left, cx));
    for by in [20., 80., 150.] {
        app.window(cx, |w, cx| {
            w.pointer_move(edge - point(px(by), px(0.)), left, cx);
        });
    }
    let end = edge - point(px(150.), px(0.));
    app.window(cx, |w, cx| w.pointer_up(end, MouseButton::Left, cx));
    settle(&app, cx);
    let wide = app.window(cx, |w, _| w.find("beside").bounds().size.width);
    assert!(wide > px(700.) && wide < px(780.), "{wide}");

    for width in [1200., 1000.] {
        resize(&app, width, cx);
        app.window(cx, |w, _| {
            let (chat, file) = (w.find("captain-panel").bounds(), w.find("beside").bounds());
            assert!(chat.size.width >= px(319.), "{width}: {chat:?}");
            assert!(file.size.width >= px(359.), "{width}: {file:?}");
            assert!(file.right() <= px(width + 1.), "{width}: {file:?}");
        });
    }
    // No room for both: the file, with the keys, then the chat with its draft.
    resize(&app, 860., cx);
    assert!(has(&app, "beside", cx) && !has(&app, "captain-input", cx));
    resize(&app, 1440., cx);
    app.window(cx, |w, _| {
        let file = w.find("beside").bounds();
        assert!(
            file.right() <= px(1441.) && file.size.width >= px(359.),
            "{file:?}"
        );
    });
    assert!(sends(&app, cx));
}

#[gpui_kit::test]
fn code_opens_at_its_line_and_the_message_box_keeps_the_keys(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    let lines: Vec<String> = (1..=400).map(|n| format!("let x{n} = {n};")).collect();
    std::fs::write(&file, lines.join("\n")).unwrap();
    let app = support::open_wide(cx, support::sample(), 1440.);
    say(&app, &format!("[the code](<{}#L300>)", file.display()), cx);
    click_words(&app, "the code", cx);
    settle(&app, cx);
    let lines_in_sight = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let page = beside::beside(cx).read(cx).page().cloned();
            page.and_then(|p| p.read(cx).lines_in_sight(cx)).unwrap()
        })
    };
    let seen = lines_in_sight(cx);
    assert!(seen.contains(&299) && !seen.contains(&200), "{seen:?}");
    typed(&app, cx);
    assert!(sends(&app, cx));
    // Another line of the same file: the page that is open goes there.
    say(&app, &format!("[line nine](<{}#L9>)", file.display()), cx);
    click_words(&app, "line nine", cx);
    settle(&app, cx);
    let seen = lines_in_sight(cx);
    assert!(seen.contains(&8) && !seen.contains(&299), "{seen:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), lines.join("\n"));
    // Away for a moment, as when the branch changes: the page is where it was.
    say(&app, &format!("[line 300](<{}#L300>)", file.display()), cx);
    click_words(&app, "line 300", cx);
    settle(&app, cx);
    let before = lines_in_sight(cx);
    let later = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        settle(&app, cx);
    };
    std::fs::remove_file(&file).unwrap();
    later(cx);
    assert!(has(&app, "reader-note", cx));
    std::fs::write(&file, lines.join("\n") + "\n").unwrap();
    later(cx);
    assert_eq!(lines_in_sight(cx), before);
}

#[gpui_kit::test]
fn a_diagram_opens_beside_the_chat_to_zoom_and_drag(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 1440.);
    say(&app, "```mermaid\ngraph TD\n  A[one] --> B[two]\n```", cx);
    app.window(cx, |_, _| ());
    app.window(cx, |w, cx| w.click("diagram-0", cx));
    settle(&app, cx);
    typed(&app, cx);
    assert!(sends(&app, cx));
    let sheet = |cx: &mut TestAppContext| {
        app.window(cx, |_, _| ());
        app.window(cx, |w, _| w.find("diagram-sheet").bounds())
    };
    let window = app.window(cx, |w, _| w.find("diagram-window").bounds());
    let fitted = sheet(cx);
    let off = fitted.center() - window.center();
    assert!(
        off.x.abs() < px(2.) && off.y.abs() < px(2.),
        "{fitted:?} {window:?}"
    );

    app.window(cx, |w, cx| w.click("diagram-larger", cx));
    let larger = sheet(cx);
    assert!((larger.size.width / fitted.size.width - 1.25).abs() < 0.02);

    app.window(cx, |w, cx| {
        let from = window.center();
        w.pointer_down(from, MouseButton::Left, cx);
        w.pointer_move(from + point(px(30.), px(20.)), Some(MouseButton::Left), cx);
        w.pointer_up(from + point(px(30.), px(20.)), MouseButton::Left, cx);
        // Let go: the pointer moves alone.
        w.pointer_move(from, None, cx);
    });
    // The drag left the keys with the message.
    app.window(cx, |w, cx| w.input("dragged", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    let calls = app.calls(cx);
    assert!(calls.iter().any(|c| c.params["text"] == "dragged"));
    let dragged = sheet(cx);
    let by = dragged.origin - larger.origin;
    assert!((by.x - px(30.)).abs() < px(1.) && (by.y - px(20.)).abs() < px(1.));

    app.window(cx, |w, cx| {
        let by = ScrollDelta::Pixels(point(px(0.), px(-15.)));
        w.scroll("diagram-window", by, cx);
    });
    assert!((sheet(cx).origin.y - dragged.origin.y + px(15.)).abs() < px(1.));

    app.window(cx, |w, cx| w.click("diagram-fit", cx));
    assert_eq!(sheet(cx), fitted);
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(!has(&app, "beside", cx));
}

/// Only a file shown beside the chat gave the keys back: after any other link the next words typed
/// were lost.
#[gpui_kit::test]
fn a_link_that_shows_nothing_here_leaves_the_keys_with_the_message(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.bin"), [0, 1, 2]).unwrap();
    // One is not there, the other is for the editor. Finder and Preview have no stand-in here.
    for name in ["gone.md", "a.bin"] {
        cx.update(|cx| cx.set_global(OpenWith(Arc::new(|_| ("ok".into(), Tone::Muted)))));
        let app = open(cx, &dir.path().join(name), 1280.);
        click_words(&app, "the report", cx);
        cx.run_until_parked();
        assert!(has(&app, "captain-notice", cx) && !has(&app, "beside", cx));
        typed(&app, cx);
        assert!(sends(&app, cx), "{name}");
    }
}

#[gpui_kit::test]
fn the_width_it_was_dragged_to_comes_back_past_the_cards(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "text\n").unwrap();
    let app = open(cx, &file, 1440.);
    cx.update(|cx| beside::beside(cx).update(cx, |b, cx| b.set_width(650., cx)));
    let wide = |cx: &mut TestAppContext| {
        settle(&app, cx);
        let width = app.window(cx, |w, _| w.find("beside").bounds().size.width);
        assert!((width - px(650.)).abs() < px(2.), "{width:?}");
    };
    // The cards stand open as it opens, and leave only then.
    assert!(has(&app, "tray", cx));
    click_words(&app, "the report", cx);
    wide(cx);
    // Too narrow for both, and wide again.
    resize(&app, 860., cx);
    resize(&app, 1440., cx);
    wide(cx);
}

#[gpui_kit::test]
fn the_button_to_the_latest_message_opens_no_diagram_under_it(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 1440.);
    let boxes: Vec<String> = (0..60).map(|n| format!("  A{n} --> A{}", n + 1)).collect();
    say(
        &app,
        &format!("```mermaid\ngraph TD\n{}\n```", boxes.join("\n")),
        cx,
    );
    settle(&app, cx);
    app.window(cx, |w, cx| {
        let up = ScrollDelta::Pixels(point(px(0.), px(900.)));
        w.scroll("captain-chat", up, cx);
    });
    settle(&app, cx);
    app.window(cx, |w, cx| {
        let list = gpui_kit::ElementId::from("captain-list");
        let button = w.find((list.clone(), "jump-to-latest")).bounds();
        assert!(w.find("diagram-0").bounds().contains(&button.center()));
        w.click((list, "jump-to-latest"), cx);
    });
    settle(&app, cx);
    assert!(!has(&app, "beside", cx));
}

#[gpui_kit::test]
fn a_picture_opens_beside_the_chat_however_it_stands_there(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shot.png");
    let grey = image::GrayImage::from_pixel(1200, 900, image::Luma([90]));
    grey.save(&file).unwrap();
    let path = file.display();
    let app = support::open_wide(cx, support::sample(), 1440.);
    let sheet = |cx: &mut TestAppContext| {
        settle(&app, cx);
        cx.run_until_parked();
        app.window(cx, |w, _| {
            assert_eq!(w.find("beside-name").label(), Some("shot.png"));
            let (all, part) = (w.find("diagram-window"), w.find("diagram-sheet"));
            (all.bounds(), part.bounds())
        })
    };
    let close = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.click("beside-close", cx));
        settle(&app, cx);
        assert!(!has(&app, "beside", cx));
    };

    // At the end of a message.
    say(&app, &format!("look\n![shot]({path})"), cx);
    settle(&app, cx);
    app.window(cx, |w, cx| w.click("captain-pic-0-0", cx));
    let (window, fitted) = sheet(cx);
    let ratio = fitted.size.width / fitted.size.height;
    assert!((ratio - 4. / 3.).abs() < 0.01, "{fitted:?}");
    assert!(fitted.left() >= window.left() && fitted.right() <= window.right());
    typed(&app, cx);
    assert!(sends(&app, cx));
    app.window(cx, |w, cx| w.click("diagram-larger", cx));
    let (_, larger) = sheet(cx);
    assert!((larger.size.width / fitted.size.width - 1.25).abs() < 0.02);
    close(cx);

    // As a link.
    say(&app, &format!("[the picture](<{path}>)"), cx);
    click_words(&app, "the picture", cx);
    sheet(cx);
    close(cx);

    // Between words.
    say(&app, &format!("look\n\n![shot]({path})\n\nmore"), cx);
    settle(&app, cx);
    cx.run_until_parked();
    settle(&app, cx);
    app.window(cx, |w, cx| {
        let at = w.find("captain-words-0").bounds().origin + point(px(40.), px(90.));
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    });
    cx.run_until_parked();
    sheet(cx);
}
