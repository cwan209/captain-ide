//! End-to-end run of the demo window through gpui-kit's driver (the same command lines a script
//! sends to the real app over `GPUI_KIT_DRIVER`), with screenshots from GPUI's real offscreen
//! renderer compared against committed baselines.
//!
//! Baselines live in tests/screens/<os>/. A missing or different screenshot fails the test and
//! leaves the actual image in target/tmp/screens/ (and in `$CAPTAIN_DESKTOP_SCREENS_OUT` when set);
//! `CAPTAIN_DESKTOP_BLESS=1` writes the actual images as the new baselines instead.
// A harness=false test binary is not cfg(test), so the test-only lint allowances do not apply.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::unwrap_used
)]

fn main() {
    #[cfg(any(target_os = "macos", captain_desktop_linux))]
    screens::run();
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod screens {
    use std::{
        future::Future as _,
        path::{Path, PathBuf},
        pin::pin,
        sync::Arc,
        task::{Context as TaskCx, Poll, Waker},
    };

    use captain_desktop::demo::{self, DemoApp, sample};
    use gpui_kit::{
        AnyWindowHandle, Entity, HeadlessAppContext,
        assets::Assets,
        component::{Theme, ThemeMode, text::CaretAffinity},
        driver::Session,
    };
    use image::RgbaImage;

    /// A pixel counts as different past this channel distance (anti-aliasing noise stays under).
    const CHANNEL_TOLERANCE: u8 = 48;
    /// Share of pixels allowed to differ: a moved or missing element changes far more.
    const MAX_DIFF_RATIO: f64 = 0.002;

    pub fn run() {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
        let (handle, app) = open(&mut cx);
        let mut session = Session::new();
        session.add_window(handle);
        let mut run = Run {
            session,
            shots: Vec::new(),
            out: scratch(),
        };

        run.shot(&mut cx, "01-plan");
        let (from, to) = selection_points(&mut cx, &app);
        run.line(
            &mut cx,
            &format!("drag {} {} to {} {} steps=6", from.0, from.1, to.0, to.1),
        );
        run.shot(&mut cx, "02-plan-selected");
        run.line(&mut cx, "click id:comment-input");
        run.line(&mut cx, "type 为什么是 3 次？写操作也要退避吗？");
        run.line(&mut cx, "click id:comment-add");
        run.expect_label(&mut cx, "id:comment-status", "已评论 #1");
        run.shot(&mut cx, "03-plan-commented");

        run.line(&mut cx, "click id:tab-diff");
        run.line(&mut cx, "wait 300");
        run.shot(&mut cx, "04-diff-split");

        run.line(&mut cx, "click id:tab-tree");
        run.shot(&mut cx, "05-tree");
        run.line(&mut cx, "click id:node-idem right");
        run.shot(&mut cx, "06-tree-menu");
        run.line(&mut cx, "click label:拆分出子任务");
        run.expect_label(
            &mut cx,
            "id:tree-status",
            "已拆分：幂等调用清单 下加了一个草稿子任务",
        );
        run.shot(&mut cx, "07-tree-split");

        let failures = compare_all(&run.shots, &run.out);
        assert!(
            failures.is_empty(),
            "screenshots differ:\n{}",
            failures.join("\n")
        );
        println!("screens: {} screenshots match", run.shots.len());
    }

    struct Run {
        session: Session,
        shots: Vec<String>,
        out: PathBuf,
    }

    impl Run {
        fn line(&mut self, cx: &mut HeadlessAppContext, line: &str) -> serde_json::Value {
            let reply = cx
                .update(|cx| self.session.execute(line, cx))
                .unwrap_or_else(|| panic!("{line}: no reply"));
            let reply: serde_json::Value = serde_json::from_str(&reply).expect("JSON reply");
            assert_eq!(reply["ok"], true, "{line}: {reply}");
            reply
        }

        fn expect_label(&mut self, cx: &mut HeadlessAppContext, selector: &str, label: &str) {
            let reply = self.line(cx, &format!("find {selector}"));
            assert_eq!(reply["elements"][0]["label"], label, "{selector}: {reply}");
        }

        fn shot(&mut self, cx: &mut HeadlessAppContext, name: &str) {
            self.line(cx, "frame 2");
            let path = self.out.join(format!("{name}.png"));
            self.line(cx, &format!("screenshot '{}'", path.display()));
            self.shots.push(name.to_owned());
        }
    }

    fn open(cx: &mut HeadlessAppContext) -> (AnyWindowHandle, Entity<DemoApp>) {
        let task = cx.update(demo::open);
        cx.run_until_parked();
        let mut task = pin!(task);
        match task.as_mut().poll(&mut TaskCx::from_waker(Waker::noop())) {
            Poll::Ready(opened) => opened.expect("the demo window opens"),
            Poll::Pending => panic!("the demo window did not open"),
        }
    }

    /// Window points just inside the first and last character of a phrase of the plan.
    fn selection_points(
        cx: &mut HeadlessAppContext,
        app: &Entity<DemoApp>,
    ) -> ((f32, f32), (f32, f32)) {
        let quote = "指数退避，最多重试 3 次";
        let at = sample::PLAN.find(quote).expect("quote in plan");
        cx.update(|cx| {
            let text = app.read(cx).plan.read(cx).text_state().read(cx);
            let caret = |offset, affinity| {
                text.bounds_for_source_offset(offset, affinity)
                    .expect("the plan was painted")
            };
            let a = caret(at, CaretAffinity::Downstream);
            let b = caret(at + quote.len(), CaretAffinity::Upstream);
            (
                (f32::from(a.origin.x) + 1., f32::from(a.center().y)),
                (f32::from(b.origin.x) - 1., f32::from(b.center().y)),
            )
        })
    }

    fn scratch() -> PathBuf {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("screens");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn baseline_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/screens")
            .join(std::env::consts::OS)
    }

    fn compare_all(names: &[String], out: &Path) -> Vec<String> {
        let bless = std::env::var_os("CAPTAIN_DESKTOP_BLESS").is_some();
        let export = std::env::var_os("CAPTAIN_DESKTOP_SCREENS_OUT").map(PathBuf::from);
        let base = baseline_dir();
        let mut failures = Vec::new();
        for name in names {
            let file = format!("{name}.png");
            let actual = out.join(&file);
            if let Some(dir) = &export {
                std::fs::create_dir_all(dir).expect("export dir");
                std::fs::copy(&actual, dir.join(&file)).expect("export screenshot");
            }
            if bless {
                std::fs::create_dir_all(&base).expect("baseline dir");
                std::fs::copy(&actual, base.join(&file)).expect("bless");
                continue;
            }
            let Ok(expected) = image::open(base.join(&file)) else {
                failures.push(format!("{file}: no baseline in {}", base.display()));
                continue;
            };
            let actual = image::open(&actual).expect("actual screenshot").to_rgba8();
            if let Some(why) = differ(&expected.to_rgba8(), &actual) {
                failures.push(format!("{file}: {why}"));
            }
        }
        failures
    }

    fn differ(expected: &RgbaImage, actual: &RgbaImage) -> Option<String> {
        if expected.dimensions() != actual.dimensions() {
            return Some(format!(
                "size {:?}, baseline {:?}",
                actual.dimensions(),
                expected.dimensions()
            ));
        }
        let differing = expected
            .pixels()
            .zip(actual.pixels())
            .filter(|(e, a)| {
                e.0.iter()
                    .zip(a.0)
                    .any(|(x, y)| x.abs_diff(y) > CHANNEL_TOLERANCE)
            })
            .count();
        let total = f64::from(expected.width()) * f64::from(expected.height());
        #[allow(clippy::cast_precision_loss)]
        let ratio = differing as f64 / total;
        (ratio > MAX_DIFF_RATIO)
            .then(|| format!("{differing} pixels differ ({:.3}%)", ratio * 100.))
    }
}
