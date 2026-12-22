//! What a click starts on this Mac (`ui::launch`): tests see the job, and nothing opens for real.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use captain_desktop::ui::launch::{Job, Launcher, launcher};
use captain_desktop::views::settings::Settings;
use captain_desktop::views::settings::view::SettingsPage;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Context, TestAppContext, base::Root, px, size};

fn click_open_config(cx: &mut TestAppContext, path: &Path) {
    cx.update(gpui_kit::init);
    let s = Settings::parse(path, "{}");
    let handle = cx.open_window(
        size(px(1000.), px(800.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| SettingsPage::new(s));
            Root::new(view, window, cx)
        },
    );
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        w.click("settings-open", cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_config_file_goes_to_the_launcher(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let jobs = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&jobs);
    cx.update(|cx| {
        cx.set_global(Launcher::new(move |job| {
            seen.lock().unwrap().push(job.clone());
            Ok(())
        }));
    });
    click_open_config(cx, &path);
    assert_eq!(*jobs.lock().unwrap(), [Job::Text(path)]);
}

#[gpui_kit::test]
#[should_panic(expected = "a test tried to open a program for real")]
fn a_test_without_a_launcher_fails_instead_of_opening(cx: &mut TestAppContext) {
    let job = Job::AirDrop(PathBuf::from("/nonexistent"));
    let _ = cx.update(|cx| launcher(cx)).run(&job);
}
