//! Images in Captain's input box: pasted, dropped or picked, shown before sending, sent as paths.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::PathBuf;

use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat, InputEvent as _, SharedString,
    TestAppContext,
};

fn png() -> Vec<u8> {
    sized(8, 8)
}

fn sized(w: u32, h: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 255, 255]))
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

/// A large image took longer to shrink, so a small one after it came first: "the first picture" was
/// another one for Claude.
#[gpui_kit::test(iterations = 5)]
fn several_images_keep_the_order_they_were_picked_in(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = (0..6)
        .map(|i| {
            let file = tmp.path().join(format!("{i}.png"));
            std::fs::write(&file, png()).unwrap();
            file
        })
        .collect();
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.click("captain-image", cx));
    cx.simulate_path_prompt_response(move |_| Some(files));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        for i in 0..6 {
            let label = format!("图片 {i}.png");
            let id = SharedString::from(format!("captain-image-{i}"));
            assert_eq!(w.find(id).label(), Some(label.as_str()));
        }
    });
}

#[gpui_kit::test]
fn every_file_that_is_no_image_is_named(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let files = ["a.txt", "b.txt"].map(|n| tmp.path().join(n));
    for f in &files {
        std::fs::write(f, "hello").unwrap();
    }
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.click("captain-image", cx));
    cx.simulate_path_prompt_response(move |_| Some(files.to_vec()));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let said = w.find("captain-image-notice").label().unwrap().to_owned();
        assert!(said.contains("a.txt") && said.contains("b.txt"), "{said}");
    });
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

/// The person types, switches to Finder with ⌘Tab and drags an image in: the last input this window
/// saw is a key, and the drag itself reaches it only as file-drop events.
#[gpui_kit::test]
fn a_file_dropped_right_after_typing_joins_the_message(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("drop.png");
    std::fs::write(&file, png()).unwrap();
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.press("a", cx);
        assert!(w.last_input_was_keyboard());
    });
    let position = app.window(cx, |w, cx| {
        let position = w.find("captain-title").bounds().center();
        let entered = FileDropEvent::Entered {
            position,
            paths: ExternalPaths([file].into_iter().collect()),
        };
        w.dispatch_event(entered.to_platform_input(), cx);
        position
    });
    app.window(cx, |w, cx| {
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

#[gpui_kit::test]
fn sent_images_show_whole_and_never_fill_the_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let file = |name: &str, w, h| {
        let p = tmp.path().join(name);
        std::fs::write(&p, sized(w, h)).unwrap();
        format!("![{name}]({})", p.display())
    };
    let body = format!(
        "手机和桌面\n\n{}\n{}\n{}",
        file("phone.png", 600, 2400),
        file("wide.png", 3000, 1000),
        file("icon.png", 32, 32)
    );
    let page = serde_json::json!({"nextCursor": null, "items": [
        {"id": "m_1", "runId": "r_1", "turnId": "t", "origin": "user", "kind": "user_text",
         "body": body, "ok": null, "createdAt": "2026-12-22T00:00:00Z"}]});
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    serde_json::json!({})
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let bubble = w.find("captain-msg-0").bounds();
        // The wide one gives way to the bubble's width.
        for (i, least, most) in [(0, 320., 320.), (1, 140., 160.), (2, 32., 32.)] {
            let b = w
                .find(gpui_kit::SharedString::from(format!("captain-pic-0-{i}")))
                .bounds();
            let height = f32::from(b.size.height) - 8.;
            assert!((least - 1.0..=most + 1.0).contains(&height), "{b:?}");
            assert!(b.right() <= bubble.right() && b.bottom() <= bubble.bottom());
        }
    });
}
