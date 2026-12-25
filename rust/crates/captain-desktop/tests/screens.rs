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

#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[path = "screens/compare.rs"]
mod compare;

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

    use super::compare::{compare_all, scratch};
    use captain_desktop::app::nav;
    use captain_desktop::demo::{self, DemoApp, plan, shop};
    use gpui_kit::{
        AnyWindowHandle, Entity, HeadlessAppContext,
        assets::Assets,
        component::{Theme, ThemeMode, text::CaretAffinity},
        driver::Session,
    };

    fn context() -> HeadlessAppContext {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            let m = if std::env::var_os("CAPTAIN_DESKTOP_SCREENS_DARK").is_some() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            Theme::change(m, None, cx);
        });
        cx
    }

    pub fn run() {
        let mut cx = context();
        let (handle, app) = open(&mut cx);
        let mut session = Session::new();
        session.add_window(handle);
        let mut run = Run {
            session,
            shots: Vec::new(),
            out: scratch("screens"),
        };

        run.shot(&mut cx, "01-plan");
        let (from, to) = selection_points(&mut cx, &app);
        run.line(
            &mut cx,
            &format!("drag {} {} to {} {} steps=6", from.0, from.1, to.0, to.1),
        );
        run.shot(&mut cx, "02-plan-selected");
        // The comment box is about the selected words.
        run.line(&mut cx, "click id:plan-note-input");
        run.line(&mut cx, "type 为什么是 3 次？写操作也要退避吗？");
        run.line(&mut cx, "click id:plan-note-send");
        // The page re-reads its comments after the call lands.
        cx.run_until_parked();
        run.line(&mut cx, "frame 2");
        run.expect_label(&mut cx, "id:plan-notice", "评论已加");
        run.shot(&mut cx, "03-plan-commented");
        // A click on the highlighted words opens their thread in the list. The line about the sent
        // comment pushed them down.
        let (from, to) = selection_points(&mut cx, &app);
        let mid = (f32::midpoint(from.0, to.0), from.1);
        run.line(&mut cx, &format!("click {} {}", mid.0, mid.1));
        run.line(&mut cx, "frame 2");
        run.line(&mut cx, "find id:plan-reply-send");
        run.shot(&mut cx, "03b-plan-thread");
        run.line(&mut cx, "key escape");
        // How it works today and after stands between the goal and the tasks.
        run.line(&mut cx, "scroll 900 400 0 -400");
        run.line(&mut cx, "frame 2");
        run.shot(&mut cx, "03b2-plan-opening");
        // Twice: one scroll stops at the rows the list has laid out.
        run.line(&mut cx, "scroll 900 400 0 -500");
        run.line(&mut cx, "frame 2");
        run.line(&mut cx, "scroll 900 400 0 -100");
        run.shot(&mut cx, "03c-plan-table");

        run.line(
            &mut cx,
            "click id:table-fold-t_00000000000000000000000000000004",
        );
        run.line(&mut cx, "scroll 900 400 0 -200");
        run.shot(&mut cx, "03d-plan-task-code");
        // Another option of a decision, found by its name under the tree.
        run.line(&mut cx, "click id:plan-go-decision-1");
        run.line(&mut cx, "frame 2");
        run.line(&mut cx, "click id:plan-pick-1-1");
        run.shot(&mut cx, "03e-plan-other-choice");

        run.line(&mut cx, "click id:tab-diff");
        run.line(&mut cx, "wait 300");
        run.shot(&mut cx, "04-diff-split");

        run.shots.extend(parts(&run.out));
        run.shots.extend(levels(&run.out));
        let failures = compare_all(&run.shots, &run.out);
        assert!(
            failures.is_empty(),
            "screenshots differ:\n{}",
            failures.join("\n")
        );
        println!("screens: {} screenshots match", run.shots.len());
    }

    /// A plan of several parts, one at a time beside its contents. In an app of its own: what the
    /// other plan kept (picks, the plan as last seen) belongs to the same task id.
    fn parts(out: &Path) -> Vec<String> {
        let mut cx = context();
        cx.update(|cx| nav::install(|_| shop::store(), cx));
        let (handle, _) = open(&mut cx);
        let mut session = Session::new();
        session.add_window(handle);
        let mut run = Run {
            session,
            shots: Vec::new(),
            out: out.to_owned(),
        };
        run.shot(&mut cx, "05-plan-parts-overview");
        run.line(&mut cx, &format!("click id:node-{}", shop::id("10")));
        run.settle(&mut cx);
        run.line(&mut cx, "scroll 700 500 0 900");
        run.shot(&mut cx, "05b-plan-one-part");
        run.shots
    }

    /// A group inside a part, folded as it starts and unfolded.
    fn levels(out: &Path) -> Vec<String> {
        let mut cx = context();
        cx.update(|cx| nav::install(|_| shop::deeper_store(), cx));
        let (handle, _) = open(&mut cx);
        let mut session = Session::new();
        session.add_window(handle);
        let mut run = Run {
            session,
            shots: Vec::new(),
            out: out.to_owned(),
        };
        run.line(&mut cx, &format!("click id:node-{}", shop::id("20")));
        run.settle(&mut cx);
        run.shot(&mut cx, "05c-plan-levels-folded");
        run.line(&mut cx, &format!("click id:table-group-{}", shop::id("22")));
        run.line(&mut cx, "frame 2");
        run.shot(&mut cx, "05d-plan-levels");
        run.line(&mut cx, "click id:tree-as-list");
        run.settle(&mut cx);
        run.shot(&mut cx, "05e-plan-task-list");
        run.shots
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

        /// Until the boxes of the tree stand still: a picture halfway shows lines through them.
        fn settle(&mut self, cx: &mut HeadlessAppContext) {
            for _ in 0..40 {
                cx.advance_clock(std::time::Duration::from_millis(33));
                self.line(cx, "frame 1");
            }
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
        let quote = "最多重试 3 次";
        let at = plan::markdown().find(quote).expect("quote in plan");
        cx.update(|cx| {
            let text = app.read(cx).plan.read(cx).text();
            let caret = |offset, affinity| {
                text.bounds_at(offset, affinity, cx)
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
}
