//! Headless tests of the Markdown reader: a file as a document, its source, its links, and what
//! happens when it changes, grows too long or goes away.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_desktop::app::nav;
use captain_desktop::app::routes::Route;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use captain_desktop::views::reader::page::ReaderPage;
use gpui_kit::base::test_support::texts;
use gpui_kit::component::Root;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{App, Context, MouseButton, ScrollDelta, TestAppContext, Window, point, px, size};

fn open(cx: &mut TestAppContext, file: &Path) -> support::TestApp {
    let app = support::open(cx, support::sample());
    app.go(cx, reader(file));
    app
}

fn reader(file: &Path) -> Route {
    Route::Reader {
        path: file.to_str().unwrap().into(),
        line: None,
    }
}

/// Every text on screen that holds `words`.
fn shows(app: &support::TestApp, words: &str, cx: &mut TestAppContext) -> bool {
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        texts(w)
            .iter()
            .any(|t| t.visible() && t.text().contains(words))
    })
}

fn look_again(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_file_reads_as_a_document_and_as_its_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("REPORT.md");
    std::fs::write(
        &file,
        "# 结论\n\n用 **SQLite**，见 <task_id>\n\n| 项 | 值 |\n|---|---|\n| 快 | 是 |\n",
    )
    .unwrap();
    let app = open(cx, &file);
    app.window(cx, |w, _| {
        assert_eq!(w.find("reader-name").label(), Some("REPORT.md"));
    });
    assert!(shows(&app, "用 SQLite，见 <task_id>", cx));
    assert!(!shows(&app, "**", cx) && !shows(&app, "|---|", cx));

    app.window(cx, |w, cx| support::click_label(w, "源码", cx));
    app.window(cx, |w, _| assert!(w.try_find("reader-source").is_some()));
    app.window(cx, |w, cx| support::click_label(w, "排版", cx));
    assert!(shows(&app, "用 SQLite", cx));
}

#[gpui_kit::test]
fn a_file_written_again_is_shown_again_until_it_goes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "one").unwrap();
    let app = open(cx, &file);
    assert!(shows(&app, "one", cx));
    std::fs::write(&file, "one and two").unwrap();
    look_again(cx);
    assert!(shows(&app, "one and two", cx));

    // Out of sight it is left alone; back on it, it is read.
    app.go(cx, Route::Home);
    std::fs::remove_file(&file).unwrap();
    look_again(cx);
    app.go(cx, reader(&file));
    look_again(cx);
    app.window(cx, |w, _| {
        assert_eq!(w.find("reader-note").label(), Some("文件已经不在了。"));
    });
}

#[gpui_kit::test]
fn the_editor_button_opens_this_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "one").unwrap();
    let app = open(cx, &file);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&opened);
    cx.update(|cx| {
        cx.set_global(OpenWith(Arc::new(move |f| {
            seen.lock().unwrap().push(f.file.clone());
            ("ok".into(), Tone::Muted)
        })));
    });
    app.window(cx, |w, cx| w.click("reader-edit", cx));
    assert_eq!(*opened.lock().unwrap(), [file]);
    app.window(cx, |w, _| {
        assert_eq!(w.find("reader-opened").label(), Some("ok"));
    });
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("reader-opened").is_none()));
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
}

#[gpui_kit::test]
fn links_lead_down_the_page_and_say_what_does_not_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    let many = "words\n\n".repeat(400);
    let text = format!("[down](#the-end)\n\n[gone](b.md)\n\n[run](run:me)\n\n{many}## The end\n");
    std::fs::write(&file, text).unwrap();
    let app = open(cx, &file);
    assert!(!shows(&app, "The end", cx));
    let notice = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let n = w.try_find("reader-notice");
            n.and_then(|n| n.label().map(str::to_owned))
        })
    };
    click_link(&app, "run", cx);
    assert!(notice(&app, cx).unwrap().contains("run:me"));
    click_link(&app, "gone", cx);
    assert_eq!(notice(&app, cx).as_deref(), Some("找不到文件 b.md"));
    click_link(&app, "down", cx);
    assert_eq!(notice(&app, cx), None);
    assert!(shows(&app, "The end", cx));
}

#[gpui_kit::test]
fn a_link_opens_another_file_at_its_line_and_back_returns(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
    std::fs::write(&a, "[other](b.md#L402)\n\n[top](b.md)\n").unwrap();
    let many = "words\n\n".repeat(200);
    std::fs::write(&b, format!("first\n\n{many}deep words\n\n{many}")).unwrap();
    let app = open(cx, &a);
    click_link(&app, "other", cx);
    let path = b.to_str().unwrap().to_owned();
    let line = Some(402);
    assert_eq!(app.route(cx), Route::Reader { path, line });
    assert!(shows(&app, "deep words", cx));
    assert!(!shows(&app, "first", cx));

    app.window(cx, |w, cx| w.press(nav::KEYS[1], cx));
    assert_eq!(app.route(cx), reader(&a));
    assert!(shows(&app, "other", cx));
}

/// How far below the top of the text the words show; draws a few frames first, as a jump takes them.
fn below_top(app: &support::TestApp, words: &str, cx: &mut TestAppContext) -> Option<f32> {
    for _ in 0..6 {
        app.window(cx, |_, _| ());
    }
    app.window(cx, |w, _| {
        let top = w.find("reader-text").bounds().top();
        let all = texts(w);
        let line = all.iter().find(|t| t.visible() && t.text() == words)?;
        Some(f32::from(line.bounds().top() - top))
    })
}

#[gpui_kit::test]
fn a_jump_puts_its_line_at_the_top(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    let many = "words\n\n".repeat(200);
    let text = format!("[down](#part)\n\n{many}## Part\n\n{many}deep\n\n{many}");
    std::fs::write(&file, &text).unwrap();
    let app = open(cx, &file);
    click_link(&app, "down", cx);
    let at = below_top(&app, "Part", cx).expect("the heading shows");
    assert!((0. ..80.).contains(&at), "{at}");

    let line = text.lines().position(|l| l == "deep").unwrap() + 1;
    let path = file.to_str().unwrap().to_owned();
    let line = u32::try_from(line).ok();
    app.go(cx, Route::Reader { path, line });
    let at = below_top(&app, "deep", cx).expect("the line shows");
    assert!((0. ..80.).contains(&at), "{at}");

    // Changed above, in the middle of the text: the page does not go back to its start.
    std::fs::write(&file, text.replace("## Part", "new\n\n## Part")).unwrap();
    look_again(cx);
    assert!(below_top(&app, "deep", cx).is_some());
}

#[gpui_kit::test]
fn the_source_stays_where_it_is_when_the_file_grows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    let text = "words\n\n".repeat(300);
    std::fs::write(&file, &text).unwrap();
    let _app = open(cx, &file);
    // The page in a window of its own, to ask it where it is.
    let mut page = None;
    let h = cx.open_window(
        size(px(900.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| ReaderPage::new(file.clone(), None, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let page = page.unwrap();
    cx.run_until_parked();
    let with = |cx: &mut TestAppContext, f: &dyn Fn(&mut Window, &mut App)| {
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    with(cx, &|w, cx| support::click_label(w, "源码", cx));
    with(cx, &|w, cx| {
        let by = ScrollDelta::Pixels(point(px(0.), px(-900.)));
        w.scroll("reader-source", by, cx);
    });
    let place = |cx: &mut TestAppContext| page.read_with(cx, ReaderPage::source_scroll);
    let before = place(cx).expect("the source is shown");
    assert!(before > 800., "{before}");
    std::fs::write(&file, format!("{text}more\n")).unwrap();
    look_again(cx);
    with(cx, &|_, _| ());
    assert_eq!(place(cx), Some(before));
}

#[gpui_kit::test]
fn a_word_about_an_opened_file_goes_away(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "[code](a.rs)\n").unwrap();
    std::fs::write(dir.path().join("a.rs"), "x").unwrap();
    let app = open(cx, &file);
    cx.update(|cx| {
        cx.set_global(OpenWith(Arc::new(|_| ("ok".into(), Tone::Muted))));
    });
    click_link(&app, "code", cx);
    app.window(cx, |w, _| assert!(w.try_find("reader-notice").is_some()));
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("reader-notice").is_none()));
}

#[gpui_kit::test]
fn an_empty_file_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("empty.md");
    std::fs::write(&file, "\n").unwrap();
    let app = open(cx, &file);
    app.window(cx, |w, _| {
        assert_eq!(w.find("reader-note").label(), Some("文件是空的。"));
    });
    std::fs::write(&file, "# 有字了\n").unwrap();
    look_again(cx);
    assert!(shows(&app, "有字了", cx));
}

/// The last columns of a table wider than the page were cut off, with no way to them (12/23).
#[gpui_kit::test]
fn a_wide_table_scrolls_to_its_last_column(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wide.md");
    let row = |what: &str| {
        let cells: Vec<_> = (0..40).map(|i| format!("{what}{i}")).collect();
        format!("| {} |\n", cells.join(" | "))
    };
    std::fs::write(
        &file,
        row("col") + &"|---".repeat(40) + "|\n" + &row("v").repeat(60),
    )
    .unwrap();
    let app = open(cx, &file);
    let last = |cx: &mut TestAppContext| {
        app.window(cx, |_, _| ());
        app.window(cx, |w, _| {
            let page = w.find("reader-text").bounds().right();
            let all = texts(w);
            let cell = all.iter().find(|t| t.text() == "v39").unwrap();
            cell.bounds().right() <= page
        })
    };
    assert!(!last(cx));
    app.window(cx, |w, cx| {
        let by = ScrollDelta::Pixels(point(px(-9000.), px(0.)));
        w.scroll("reader-text", by, cx);
    });
    assert!(last(cx));
}

#[gpui_kit::test]
fn a_patch_reads_as_its_diff_and_as_its_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pr.diff");
    let patch = |new: &str| {
        format!(
            "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -1 +1 @@\n-old\n+{new}\ndiff --git a/b.go b/b.go\n--- a/b.go\n+++ b/b.go\n@@ -1 +1 @@\n-x\n+y\n"
        )
    };
    std::fs::write(&file, patch("new")).unwrap();
    let app = open(cx, &file);
    let has = |app: &support::TestApp, id: &'static str, cx: &mut TestAppContext| {
        app.window(cx, |w, _| w.try_find(id).is_some())
    };
    assert!(has(&app, "patch-diff", cx) && has(&app, "patch-files", cx));
    app.window(cx, |w, cx| support::click_label(w, "原文", cx));
    assert!(has(&app, "reader-source", cx) && !has(&app, "patch-diff", cx));
    app.window(cx, |w, cx| support::click_label(w, "改动", cx));
    assert!(has(&app, "patch-diff", cx));

    // Written over with something else, it is text.
    std::fs::write(&file, "no patch at all\n").unwrap();
    look_again(cx);
    assert!(has(&app, "reader-source", cx));
    std::fs::write(&file, patch("newer")).unwrap();
    look_again(cx);
    assert!(has(&app, "patch-diff", cx));
}
