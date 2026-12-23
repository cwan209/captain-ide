//! Driver run of the app's pages on a fake store, with screenshots from GPUI's real offscreen
//! renderer compared against tests/screens/<os>/ (see `screens/compare.rs`). Every step is a
//! driver command line, the same a script sends the real app over `GPUI_KIT_DRIVER`.
//!
//! A page line adds its own section: fake answers in `answer`, steps in a function of its own.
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
    pages::run();
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod pages {
    use std::{
        future::Future as _,
        path::PathBuf,
        pin::pin,
        sync::Arc,
        task::{Context as TaskCx, Poll, Waker},
    };

    use captain_desktop::app::{frame::Frame, nav, routes::Route};
    use captain_desktop::store::Store;
    use captain_desktop::store::model::{Ask, Captain, CaptainRun, Data, Node, Run as DaemonRun};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Context, HeadlessAppContext, WindowBounds,
        WindowOptions,
        assets::Assets,
        base::Root,
        component::{Theme, ThemeMode},
        driver::Session,
        point, px, size,
    };
    use serde_json::{Value, json};

    use super::compare::{compare_all, scratch};

    pub fn run() {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        // Baselines are light; CAPTAIN_DESKTOP_SCREENS_DARK=1 renders dark ones to look at by eye.
        let mode = if std::env::var_os("CAPTAIN_DESKTOP_SCREENS_DARK").is_some() {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        cx.update(|cx| Theme::change(mode, None, cx));
        let mut run = Run {
            session: Session::new(),
            shots: Vec::new(),
            out: scratch("pages-screens"),
        };
        let window = open(&mut cx);
        run.session.add_window(window);

        captain_desktop::problems::facts::pin("2026-12-22 09:41", "macOS 26.0");
        new_task(&mut cx, &mut run);
        connectors(&mut cx, &mut run);
        home(&mut cx, &mut run);
        archive(&mut cx, &mut run);
        library(&mut cx, &mut run);
        problems(&mut cx, &mut run);
        outputs(&mut cx, &mut run);

        let failures = compare_all(&run.shots, &run.out);
        assert!(
            failures.is_empty(),
            "screenshots differ:\n{}",
            failures.join("\n")
        );
        println!("pages: {} screenshots match", run.shots.len());
    }

    /// ⌘N: an empty box is refused under it (`newtask_ui.rs` sends one).
    fn new_task(cx: &mut HeadlessAppContext, run: &mut Run) {
        run.go(cx, Route::NewTask);
        run.shot(cx, "n-01-new-task");
        run.line(cx, "click id:new-task-submit");
        run.find(cx, "id:new-task-empty");
        run.shot(cx, "n-02-new-task-empty");
    }

    /// Line N: the connectors list, then a sign-in waiting for its callback.
    fn connectors(cx: &mut HeadlessAppContext, run: &mut Run) {
        run.go(cx, Route::Connectors);
        run.find(cx, "id:status-jira");
        run.shot(cx, "n-03-connectors");
        run.line(cx, "click id:login-slack");
        run.find(cx, "id:pending-url");
        run.shot(cx, "n-04-connector-sign-in");
    }

    /// Line H: Home with a permission and a plan card in the tray, one answered, and the
    /// sidebar's task menu.
    fn home(cx: &mut HeadlessAppContext, run: &mut Run) {
        cx.update(|cx| nav::store(cx).update(cx, |s, cx| s.set_data(home_data(), cx)));
        run.go(cx, Route::Home);
        // The tray fades in on the clock.
        step(cx, 600);
        run.shot(cx, "h-01-home");
        run.line(cx, "click id:ask-a_1-0");
        step(cx, 600);
        run.line(cx, "click id:task-t_root right");
        run.shot(cx, "h-03-sidebar-menu");
        run.line(cx, "key escape");
        // A button's shortcut shows when the pointer rests on it (Luke 12/21).
        run.line(cx, "move id:sidebar-new");
        // The harness answers `wait` without running timers; the tooltip's delay needs the clock.
        cx.advance_clock(std::time::Duration::from_millis(800));
        cx.run_until_parked();
        run.shot(cx, "h-05-new-task-tooltip");
    }

    /// Lets `ms` go by in the short steps the strip's timer takes.
    fn step(cx: &mut HeadlessAppContext, ms: u64) {
        for _ in 0..ms / 50 {
            cx.advance_clock(std::time::Duration::from_millis(50));
            cx.run_until_parked();
        }
    }

    /// 报告问题 with the real renderer taking the picture: the box, then the list.
    fn problems(cx: &mut HeadlessAppContext, run: &mut Run) {
        run.go(cx, Route::Home);
        // The tray fades in on the clock.
        step(cx, 600);
        run.line(cx, "click id:report-problem");
        run.line(cx, "type 右边的卡片看不出要我做什么");
        // The box fades in on the clock.
        cx.advance_clock(std::time::Duration::from_millis(800));
        cx.run_until_parked();
        run.shot(cx, "p-01-report-problem");
        run.line(cx, "key enter");
        run.line(cx, "click id:problem-count");
        run.label(cx, "id:problem-0", "右边的卡片看不出要我做什么");
    }

    /// The archive with one row's question open.
    fn archive(cx: &mut HeadlessAppContext, run: &mut Run) {
        run.go(cx, Route::Archive);
        run.line(cx, "click id:delete-t_old2");
        run.settle(cx);
        run.shot(cx, "l-01-archive");
    }

    /// A replaced page, between the list and what it has to do with.
    fn library(cx: &mut HeadlessAppContext, run: &mut Run) {
        let slug = Some("登录改用短信验证码".into());
        run.go(cx, Route::Wiki { slug });
        run.settle(cx);
        run.shot(cx, "l-02-library-knowledge");
    }

    /// The other shelf, on an output that is plain text. Last, because the time it takes would
    /// bring back the card answered in [`home`] (`asks/held.rs`); here the daemon has closed it.
    fn outputs(cx: &mut HeadlessAppContext, run: &mut Run) {
        cx.update(|cx| {
            nav::store(cx).update(cx, |s, cx| {
                let mut data = home_data();
                data.loose_asks.retain(|a| a.id != "a_1");
                s.set_data(data, cx);
            });
        });
        run.go(cx, Route::Artifacts);
        run.settle(cx);
        run.shot(cx, "l-03-library-outputs");
    }

    fn wiki_page(id: &str, title: &str, kind: &str, author: &str) -> Value {
        let old = id == "w_3";
        json!({"id": id, "slug": title, "title": title, "kind": kind, "author": author,
            "state": if old { "superseded" } else { "current" },
            "supersededBy": if old { json!("w_1") } else { Value::Null },
            "supersededReason": if old { json!("短信会晚到，还要花钱") } else { Value::Null },
            "labels": [], "createdAt": "2025-12-09T04:00:00Z", "updatedAt": "2025-12-09T04:00:00Z",
            "version": 1, "body": "用短信验证码代替密码。\n\n## 为什么\n\n- 用户不用记密码\n- 每个手机都能收"})
    }

    fn home_data() -> Data {
        let node = |id: &str, parent: Option<&str>, title: &str, state: &str| Node {
            id: id.into(),
            title: title.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        };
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

    fn answer(method: &str) -> Value {
        match method {
            "connector.list" => json!({"items": [
                connector("jira", "connected", None),
                connector("slack", "needs_login", None),
                connector("linear", "error", Some("OAuth discovery failed: 404")),
            ]}),
            "connector.login" => json!({
                "authorizeUrl": "https://auth.example.com/authorize?client_id=captain&state=x",
                "expiresAt": "2026-12-20T05:00:00Z",
            }),
            "task.tree" => {
                let old = |id: &str, parent: Option<&str>, title: &str, at: &str, usd: f64| {
                    json!({"id": id, "title": title, "parentId": parent, "displayState": "done",
                        "archivedAt": at, "badges": {"costUsd": usd}})
                };
                // Another year, so the date does not depend on the day the test runs.
                json!({"deps": [], "nodes": [
                    old("t_old1", None, "清理旧的 worktree", "2025-12-20T04:00:00Z", 0.41),
                    old("t_kid1", Some("t_old1"), "列出没人用的目录", "2025-12-20T04:00:00Z", 0.),
                    old("t_old2", None, "试一下新的图表库", "2025-12-18T04:00:00Z", 1.12),
                    old("t_old3", None, "修 README 里的死链接", "2025-12-16T04:00:00Z", 0.06),
                ]})
            }
            "wiki.list" => json!({"items": [
                wiki_page("w_1", "登录改用 passkey", "decision", "captain"),
                wiki_page("w_2", "现有的 4 个登录入口", "research", "captain"),
                wiki_page("w_3", "登录改用短信验证码", "decision", "user"),
            ]}),
            "wiki.show" => json!({
            "page": wiki_page("w_3", "登录改用短信验证码", "decision", "user"),
            "links": [
                {"direction": "out", "role": "source", "kind": "task", "id": "t_b",
                    "title": "写测试", "state": "done", "deleted": false},
                {"direction": "in", "role": "supersedes", "kind": "wiki", "id": "w_1",
                    "title": "登录改用 passkey", "state": "current", "deleted": false},
            ]}),
            "artifact.list" => {
                let made = |id: &str, task: &str, kind: &str, r: &str, title: &str| {
                    json!({"id": id, "taskId": task, "kind": kind, "ref": r, "title": title,
                        "state": "final", "createdBy": "captain",
                        "createdAt": "2025-12-20T04:00:00Z"})
                };
                json!({"items": [
                    made("af_1", "t_b", "evidence", "14 条接口测试全过，用时 6 秒。", "注册接口测试：14 条全过"),
                    made("af_2", "t_a", "pr", "https://github.com/o/r/pull/7", "给 capi 加重试"),
                    made("af_3", "t_docs", "report", "/nowhere/week.md", "第 51 周周报"),
                ]})
            }
            "task.delete" => json!({"tasks": 1, "runs": 5, "bytesFreed": 0, "dirtyWorktrees": [],
                "unmergedBranches": ["b"], "openPrs": [], "repo": "/w/captain-ide"}),
            _ => json!({}),
        }
    }

    fn connector(name: &str, state: &str, error: Option<&str>) -> Value {
        json!({
            "name": name,
            "url": format!("https://mcp.{name}.example.com/sse"),
            "roles": ["worker", "captain"],
            "autoApprove": ["search", "get_issue"],
            "state": state,
            "expiresAt": null,
            "lastError": error,
        })
    }

    struct Run {
        session: Session,
        shots: Vec<String>,
        out: PathBuf,
    }

    impl Run {
        fn line(&mut self, cx: &mut HeadlessAppContext, line: &str) -> Value {
            let reply = cx
                .update(|cx| self.session.execute(line, cx))
                .unwrap_or_else(|| panic!("{line}: no reply"));
            cx.run_until_parked();
            let reply: Value = serde_json::from_str(&reply).expect("JSON reply");
            assert_eq!(reply["ok"], true, "{line}: {reply}");
            reply
        }

        fn find(&mut self, cx: &mut HeadlessAppContext, selector: &str) {
            self.line(cx, "frame 1");
            self.line(cx, &format!("find {selector}"));
        }

        fn label(&mut self, cx: &mut HeadlessAppContext, selector: &str, want: &str) {
            self.line(cx, "frame 1");
            let reply = self.line(cx, &format!("find {selector}"));
            assert_eq!(reply["elements"][0]["label"], want, "{selector}: {reply}");
        }

        fn go(&mut self, cx: &mut HeadlessAppContext, to: Route) {
            cx.update(|cx| nav::go(to, cx));
            cx.run_until_parked();
            self.line(cx, "frame 2");
        }

        /// Folds, fades and slides run on the clock.
        fn settle(&mut self, cx: &mut HeadlessAppContext) {
            self.line(cx, "frame 2");
            cx.advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        }

        fn shot(&mut self, cx: &mut HeadlessAppContext, name: &str) {
            self.line(cx, "frame 2");
            let path = self.out.join(format!("{name}.png"));
            self.line(cx, &format!("screenshot '{}'", path.display()));
            self.shots.push(name.to_owned());
        }
    }

    fn open(cx: &mut HeadlessAppContext) -> AnyWindowHandle {
        let data = Data {
            connected: true,
            loaded: true,
            ..Data::default()
        };
        cx.update(|cx| {
            let shell = nav::install(|_| Store::fake(data), cx);
            shell.store.update(cx, |store, _| {
                store.answer_with(|method, _| Ok(answer(method)));
            });
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(1280.), px(820.)),
            })),
            ..Default::default()
        };
        let task = cx.update(|cx| {
            cx.open_window(options, |window, cx| {
                let frame = cx.new(|cx: &mut Context<Frame>| Frame::new(window, cx));
                cx.new(|cx| Root::new(frame, window, cx))
            })
        });
        cx.run_until_parked();
        let mut task = pin!(task);
        match task.as_mut().poll(&mut TaskCx::from_waker(Waker::noop())) {
            Poll::Ready(opened) => opened.expect("the app window opens").into(),
            Poll::Pending => panic!("the app window did not open"),
        }
    }
}
