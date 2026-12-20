//! Home, sidebar and Captain panel (line H) through gpui-kit's driver, with screenshots from
//! GPUI's real offscreen renderer compared against tests/screens/<os>/h-*.png. Same rules as
//! tests/screens.rs: a missing or different screenshot fails; `CAPTAIN_DESKTOP_BLESS=1` writes the
//! actual images as baselines; `CAPTAIN_DESKTOP_SCREENS_OUT` also exports them (CI review branch).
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

    use captain_desktop::app::frame::Frame;
    use captain_desktop::app::nav;
    use captain_desktop::store::Store;
    use captain_desktop::store::model::{Ask, Captain, CaptainRun, Data, Node, Run as DaemonRun};
    use gpui_kit::{
        AppContext as _, Bounds, HeadlessAppContext, WindowBounds, WindowOptions,
        assets::Assets,
        component::{Theme, ThemeMode},
        driver::Session,
        px, size,
    };
    use image::RgbaImage;

    const CHANNEL_TOLERANCE: u8 = 48;
    const MAX_DIFF_RATIO: f64 = 0.002;

    pub fn run() {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
        cx.update(|cx| nav::install(|_| Store::fake(sample()), cx));
        let task = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Frame::new(window, cx))
            })
        });
        cx.run_until_parked();
        let handle = match pin!(task)
            .as_mut()
            .poll(&mut TaskCx::from_waker(Waker::noop()))
        {
            Poll::Ready(opened) => opened.expect("the window opens").0,
            Poll::Pending => panic!("the window did not open"),
        };
        let mut session = Session::new();
        session.add_window(handle);
        let mut run = Run {
            session,
            shots: Vec::new(),
            out: scratch(),
        };

        run.shot(&mut cx, "h-01-home");
        // ] to the plan card and back, then allow the permission with two presses of Y.
        run.line(&mut cx, "key y");
        run.expect_label(&mut cx, "id:asks-notice", "再按一次 Y 确认");
        run.shot(&mut cx, "h-02-allow-armed");
        run.line(&mut cx, "key y");
        // The fake store answers on the executor.
        cx.run_until_parked();
        run.expect_label(&mut cx, "id:asks-notice", "允许：已发出");
        run.line(&mut cx, "click id:task-t_root right");
        cx.run_until_parked();
        run.shot(&mut cx, "h-03-sidebar-menu");
        run.line(&mut cx, "key escape");
        run.line(&mut cx, "click id:captain-wide");
        run.shot(&mut cx, "h-04-captain-wide");

        let failures = compare_all(&run.shots, &run.out);
        assert!(
            failures.is_empty(),
            "screenshots differ:\n{}",
            failures.join("\n")
        );
        println!("home screens: {} screenshots match", run.shots.len());
    }

    fn node(id: &str, parent: Option<&str>, title: &str, state: &str) -> Node {
        Node {
            id: id.into(),
            title: title.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        }
    }

    fn sample() -> Data {
        let ask = |id: &str, task: &str, kind: &str, body: &str| Ask {
            id: id.into(),
            task_id: Some(task.into()),
            kind: kind.into(),
            body: body.into(),
            state: "open".into(),
            ..Ask::default()
        };
        let mut data = Data {
            nodes: vec![
                node("t_root", None, "重写登录流程", "running"),
                node("t_a", Some("t_root"), "加重试", "running"),
                node("t_b", Some("t_root"), "写测试", "done"),
                node("t_docs", None, "整理文档", "draft"),
            ],
            loose_asks: vec![
                ask("a_1", "t_a", "permission", "允许运行 cargo test？"),
                ask(
                    "a_2",
                    "t_docs",
                    "plan_review",
                    "Plan draft \"整理文档\" waits for your review.",
                ),
            ],
            captain: Some(Captain {
                mode: "terminal".into(),
                run: Some(CaptainRun {
                    state: "idle".into(),
                    model: "opus".into(),
                    ctx_pct: Some(12.0),
                    cost_usd: Some(0.42),
                    ..CaptainRun::default()
                }),
                ..Captain::default()
            }),
            connected: true,
            loaded: true,
            ..Data::default()
        };
        data.runs.insert(
            "r_cap".into(),
            DaemonRun {
                id: "r_cap".into(),
                role: "captain".into(),
                ..DaemonRun::default()
            },
        );
        data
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

    fn scratch() -> PathBuf {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("home-screens");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn compare_all(names: &[String], out: &Path) -> Vec<String> {
        let bless = std::env::var_os("CAPTAIN_DESKTOP_BLESS").is_some();
        let export = std::env::var_os("CAPTAIN_DESKTOP_SCREENS_OUT").map(PathBuf::from);
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/screens")
            .join(std::env::consts::OS);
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
