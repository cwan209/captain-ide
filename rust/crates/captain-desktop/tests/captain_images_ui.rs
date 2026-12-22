//! Images in Captain's input box: pasted, dropped or picked, shown before sending, sent as paths.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::PathBuf;

use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat, InputEvent as _,
    TestAppContext,
};

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 255, 255]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn paste_image(app: &support::TestApp, cx: &mut TestAppContext) {
    let image = Image::from_bytes(ImageFormat::Png, png());
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx);
    });
    cx.run_until_parked();
}

fn sent(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.calls(cx)
        .iter()
        .filter(|c| c.method == "captain.send")
        .map(|c| c.params["text"].as_str().unwrap().to_owned())
        .collect()
}

/// The path in a `![name](path)` line.
fn path_in(line: &str) -> PathBuf {
    let (_, p) = line.strip_suffix(')').unwrap().split_once("](").unwrap();
    PathBuf::from(p)
}

#[gpui_kit::test]
fn a_pasted_image_shows_and_goes_with_the_words(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let app = support::open(cx, support::sample());
    paste_image(&app, cx);
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-image-0").label(), Some("图片 image"));
    });
    app.window(cx, |w, cx| {
        w.input("这是什么", cx);
        w.press("enter", cx);
    });
    let texts = sent(&app, cx);
    let (words, line) = texts[0].split_once("\n\n").unwrap();
    assert_eq!(words, "这是什么");
    assert_eq!(std::fs::read(path_in(line)).unwrap(), png());
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-image-0").is_none());
        assert!(
            w.find("captain-msg-0")
                .label()
                .unwrap()
                .contains("![image](")
        );
    });
}

#[gpui_kit::test]
fn an_image_taken_out_is_not_sent_and_its_copy_goes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let app = support::open(cx, support::sample());
    paste_image(&app, cx);
    paste_image(&app, cx);
    app.window(cx, |w, cx| w.click("captain-image-remove-0", cx));
    app.window(cx, |w, cx| {
        assert!(w.try_find("captain-image-1").is_none());
        w.click("captain-input", cx);
        w.press("enter", cx);
    });
    let texts = sent(&app, cx);
    assert_eq!(texts[0].lines().count(), 1, "{texts:?}");
    assert!(path_in(&texts[0]).is_file());
}

#[gpui_kit::test]
fn picked_files_that_are_no_image_are_refused_by_name(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let (good, bad) = (tmp.path().join("登录.png"), tmp.path().join("notes.txt"));
    std::fs::write(&good, png()).unwrap();
    std::fs::write(&bad, "hello").unwrap();
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.click("captain-image", cx));
    cx.simulate_path_prompt_response(|_| Some(vec![good, bad]));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-image-0").label(), Some("图片 登录.png"));
        assert!(w.try_find("captain-image-1").is_none());
        let said = w.find("captain-image-notice").label().unwrap().to_owned();
        assert!(said.contains("notes.txt"), "{said}");
    });
}

#[gpui_kit::test]
fn a_file_dropped_on_the_conversation_joins_the_message(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("drop.png");
    std::fs::write(&file, png()).unwrap();
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| {
        let position = w.find("captain-title").bounds().center();
        let entered = FileDropEvent::Entered {
            position,
            paths: ExternalPaths([file].into_iter().collect()),
        };
        w.dispatch_event(entered.to_platform_input(), cx);
        w.render_frame(cx);
        w.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-image-0").label(), Some("图片 drop.png"));
    });
}

#[gpui_kit::test]
fn copied_text_still_pastes_as_text(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("你好".into())));
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx);
    });
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(sent(&app, cx), ["你好"]);
}

#[gpui_kit::test]
fn a_message_that_could_not_be_sent_comes_back_whole(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|m, _| {
                if m == "captain.send" {
                    Err(CaptainError::new(ErrorCode::Internal, "no"))
                } else {
                    Ok(serde_json::json!({}))
                }
            });
        });
    });
    paste_image(&app, cx);
    app.window(cx, |w, cx| {
        w.input("看看", cx);
        w.press("enter", cx);
    });
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-image-0").is_some());
        assert!(w.try_find("captain-msg-0").is_none());
    });
    app.window(cx, |w, cx| w.press("enter", cx));
    let texts = sent(&app, cx);
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[0], texts[1]);
}
