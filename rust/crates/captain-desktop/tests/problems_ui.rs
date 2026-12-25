//! 报告问题: the button, the box with its black-out, the list page and its PDF.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::problems::store::Problem;
use captain_desktop::views::problems::{compose::Camera, shelf};
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, point, px, size};
use image::{Rgba, RgbaImage};

const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);

const REPORT: &str = captain_desktop::app::shell::KEYS[5];
const ALL: &str = if cfg!(target_os = "macos") {
    "cmd-a"
} else {
    "ctrl-a"
};

/// The app with its reports in `home` and a white window picture.
fn open(home: &std::path::Path, cx: &mut TestAppContext) -> support::TestApp {
    cx.executor().allow_parking();
    cx.update(|cx| {
        shelf::install(home, cx);
        cx.set_global(Camera(|_| {
            Ok(RgbaImage::from_pixel(1280, 820, Rgba([255, 255, 255, 255])))
        }));
    });
    support::open(cx, support::sample())
}

fn kept(cx: &mut TestAppContext) -> Vec<Problem> {
    cx.update(|cx| shelf::shelf(cx).read(cx).list.clone())
}

fn note(app: &support::TestApp, text: &str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.click("report-problem", cx));
    app.window(cx, |w, cx| {
        w.input(text, cx);
        w.press("enter", cx);
    });
}

#[gpui_kit::test]
fn one_press_one_sentence_enter_and_it_is_kept(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.go(
        cx,
        Route::Task {
            id: "t_root".into(),
            tab: TaskTab::Report,
        },
    );
    app.window(cx, |w, _| assert!(w.try_find("problem-count").is_none()));
    note(&app, "字太小", cx);
    let list = kept(cx);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].text, "字太小");
    assert_eq!(list[0].page, "任务页 › 报告", "no task title");
    assert!(list[0].about.contains("1280×820"), "{}", list[0].about);
    app.window(cx, |w, cx| {
        assert!(w.try_find("problem-box").is_none(), "the box closed");
        w.click("problem-count", cx);
    });
    assert_eq!(app.route(cx), Route::Problems);
    app.window(cx, |w, _| {
        assert_eq!(w.find("problem-0").label(), Some("字太小"));
    });
}

/// Enter kept the report whichever button had the focus ring.
#[gpui_kit::test]
fn enter_on_cancel_keeps_nothing(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.press(REPORT, cx));
    app.window(cx, |w, cx| w.input("不想留", cx));
    app.window(cx, |w, cx| w.press("tab", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    app.window(cx, |w, _| assert!(w.try_find("problem-box").is_none()));
    assert!(kept(cx).is_empty());
}

/// One Escape threw the sentence and the picture away.
#[gpui_kit::test]
fn escape_asks_before_it_throws_words_away(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    let there = |cx: &mut TestAppContext| {
        support::wait(cx, 500);
        app.window(cx, |w, _| w.try_find("problem-box").is_some())
    };
    app.window(cx, |w, cx| w.press(REPORT, cx));
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(!there(cx), "nothing to lose");
    app.window(cx, |w, cx| w.press(REPORT, cx));
    assert!(there(cx), "a new box");
    app.window(cx, |w, cx| w.input("字太小", cx));
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(there(cx));
    app.window(cx, |w, cx| {
        let said = w.find("problem-notice").label().map(str::to_owned);
        assert!(said.is_some_and(|s| s.contains("再按一次 Esc")));
        w.input("了", cx);
    });
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(there(cx), "written on: asked again");
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(!there(cx));
    assert!(kept(cx).is_empty());
}

#[gpui_kit::test]
fn a_drag_blacks_out_that_part_and_undo_takes_it_back(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.press(REPORT, cx));
    // Twice over the left half, then one taken back.
    for part in [1.0, 0.5] {
        let b = app.window(cx, |w, _| w.find("problem-picture").bounds());
        app.window(cx, |w, cx| {
            let to = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height * part,
            );
            w.pointer_down(b.origin + point(px(1.), px(1.)), MouseButton::Left, cx);
            w.pointer_move(to, Some(MouseButton::Left), cx);
            w.pointer_up(to, MouseButton::Left, cx);
        });
    }
    app.window(cx, |w, cx| {
        assert_eq!(w.find("problem-picture").label(), Some("截图，涂黑了 2 处"));
        w.click("problem-undo", cx);
    });
    app.window(cx, |w, cx| w.click("problem-save", cx));
    let list = kept(cx);
    let files = cx.update(|cx| shelf::shelf(cx).read(cx).files.clone());
    let saved = files.load_picture(&list[0].id).unwrap();
    assert_eq!(saved.get_pixel(300, 400), &BLACK);
    assert_ne!(saved.get_pixel(900, 400), &BLACK);
}

/// Presses at the picture's corner and moves to its middle, then `rest`; what the box shows black
/// must be black in the saved picture.
fn drag_then(cx: &mut TestAppContext, rest: fn(&support::TestApp, &mut TestAppContext)) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.press(REPORT, cx));
    let b = app.window(cx, |w, _| w.find("problem-picture").bounds());
    app.window(cx, |w, cx| {
        w.pointer_down(b.origin + point(px(1.), px(1.)), MouseButton::Left, cx);
        w.pointer_move(b.center(), Some(MouseButton::Left), cx);
    });
    rest(&app, cx);
    app.window(cx, |w, cx| w.press("enter", cx));
    let list = kept(cx);
    let files = cx.update(|cx| shelf::shelf(cx).read(cx).files.clone());
    let saved = files.load_picture(&list[0].id).unwrap();
    assert_eq!(saved.get_pixel(300, 200), &BLACK);
    assert_ne!(saved.get_pixel(900, 700), &BLACK);
}

#[gpui_kit::test]
fn a_quick_drag_out_of_the_box_covers_up_to_where_it_was_let_go(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.press(REPORT, cx));
    let b = app.window(cx, |w, _| w.find("problem-picture").bounds());
    app.window(cx, |w, cx| {
        w.pointer_down(b.center(), MouseButton::Left, cx);
        w.pointer_up(point(px(2.), px(2.)), MouseButton::Left, cx);
        w.press("enter", cx);
    });
    let list = kept(cx);
    let files = cx.update(|cx| shelf::shelf(cx).read(cx).files.clone());
    let saved = files.load_picture(&list[0].id).unwrap();
    assert_eq!(saved.get_pixel(0, 0), &BLACK);
    assert_ne!(saved.get_pixel(900, 700), &BLACK);
}

#[gpui_kit::test]
fn a_drag_whose_release_was_never_seen_ends_and_is_saved_black(cx: &mut TestAppContext) {
    drag_then(cx, |app, cx| {
        app.window(cx, |w, cx| {
            let b = w.find("problem-picture").bounds();
            w.pointer_move(b.origin + b.size.into(), None, cx);
        });
    });
}

#[gpui_kit::test]
fn a_drag_still_held_when_enter_is_pressed_is_saved_black(cx: &mut TestAppContext) {
    drag_then(cx, |_, _| {});
}

#[gpui_kit::test]
fn cancel_keeps_nothing_and_a_second_press_opens_one_box(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.click("report-problem", cx));
    app.window(cx, |w, cx| {
        w.input("写到一半", cx);
        w.press(REPORT, cx);
    });
    app.window(cx, |w, cx| w.click("problem-cancel", cx));
    app.window(cx, |w, _| assert!(w.try_find("problem-box").is_none()));
    assert!(kept(cx).is_empty());
    // And the button works again.
    note(&app, "第二次", cx);
    assert_eq!(kept(cx).len(), 1);
}

#[gpui_kit::test]
fn packing_makes_one_pdf_and_a_change_throws_it_away(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    note(&app, "一", cx);
    note(&app, "二", cx);
    app.go(cx, Route::Problems);
    app.window(cx, |w, cx| w.click("problems-pack", cx));
    let pdf = cx.update(|cx| shelf::shelf(cx).read(cx).packed.clone());
    let pdf = pdf.expect("packed");
    assert!(pdf.is_file());
    app.window(cx, |w, _| {
        let name = w.find("problems-packed").label().unwrap().to_owned();
        assert!(name.starts_with("Quoll问题报告-20"), "{name}");
    });
    // Deleting asks once, on the button itself.
    app.window(cx, |w, cx| w.double_click("problem-delete-0", cx));
    assert_eq!(kept(cx).len(), 2);
    app.window(cx, |w, cx| w.click("problem-delete-0", cx));
    assert_eq!(kept(cx).len(), 1);
    assert!(!pdf.exists(), "it still held the deleted report");
    app.window(cx, |w, cx| {
        assert!(w.try_find("problems-packed").is_none());
        w.click("problem-open-0", cx);
    });
    app.window(cx, |w, cx| {
        w.press(ALL, cx);
        w.input("改过", cx);
        w.press("enter", cx);
    });
    assert_eq!(kept(cx)[0].text, "改过");
}

#[gpui_kit::test]
fn a_picture_that_cannot_be_taken_says_so(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    cx.update(|cx| cx.set_global(Camera(|_| Err("no renderer".into()))));
    app.window(cx, |w, cx| w.click("report-problem", cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("problem-box").is_none());
        assert!(w.try_find("notification").is_some());
    });
}

#[gpui_kit::test]
fn the_box_stays_in_a_window_made_smaller(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    app.window(cx, |w, cx| w.click("report-problem", cx));
    let tall = app.window(cx, |w, _| w.find("problem-picture").bounds().size.height);
    for (width, height) in [(800., 560.), (1280., 820.)] {
        cx.simulate_window_resize(app.handle.into(), gpui_kit::size(px(width), px(height)));
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let save = w.find("problem-save").bounds();
            assert!(
                save.bottom() <= px(height) && save.right() <= px(width),
                "{save:?} outside {width}×{height}"
            );
        });
    }
    let again = app.window(cx, |w, _| w.find("problem-picture").bounds().size.height);
    assert_eq!(again, tall);
}

/// English at the largest text size: half of the buttons stood outside a small window.
#[gpui_kit::test]
fn a_small_window_with_large_text_keeps_the_buttons_inside(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    captain_desktop::ui::language::set_for_this_thread(Some(true));
    let app = open(tmp.path(), cx);
    note(&app, "too small", cx);
    app.go(cx, Route::Problems);
    cx.update(|cx| {
        gpui_kit::component::Theme::global_mut(cx).font_size = px(22.4);
        cx.refresh_windows();
    });

    cx.simulate_window_resize(app.handle.into(), size(px(900.), px(700.)));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        for id in [
            "problems-send",
            "problems-pack",
            "problem-open-0",
            "problem-delete-0",
        ] {
            let b = w.find(id).bounds();
            assert!(b.right() <= px(900.), "{id} ends at {:?}", b.right());
        }
    });
    captain_desktop::ui::language::set_for_this_thread(None);
}
