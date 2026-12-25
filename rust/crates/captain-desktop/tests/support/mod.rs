//! Helpers for headless UI tests of the app (every page line uses these): open the real frame on
//! a fake store with fixed data, then drive it with gpui-kit's test events.
//!
//! ```ignore
//! mod support;
//! let app = support::open(cx, support::sample());
//! app.window(cx, |w, cx| w.click("needs-you", cx));
//! app.window(cx, |w, _| assert!(w.try_find("tray").is_some()));
//! ```
#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::unused_self
)]

use captain_desktop::app::frame::Frame;
use captain_desktop::app::nav;
use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Ask, Data, Node};
use captain_desktop::store::{FakeCall, Store};
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, MouseButton, TestAppContext, Window, WindowHandle,
    base::Root, px, size,
};

pub struct TestApp {
    pub handle: WindowHandle<Root>,
    pub frame: Entity<Frame>,
    pub store: Entity<Store>,
}

/// Opens the frame at 1280×820 on a fake store holding `data`.
pub fn open(cx: &mut TestAppContext, data: Data) -> TestApp {
    open_wide(cx, data, 1280.)
}

/// As [`open`], in a window `width` wide.
#[allow(dead_code)] // each test binary uses its own part of this module
pub fn open_wide(cx: &mut TestAppContext, data: Data, width: f32) -> TestApp {
    cx.update(gpui_kit::init);
    cx.update(captain_desktop::ui::markdown::install);
    let shell = cx.update(|cx| {
        let shell = nav::install(|_| Store::fake(data), cx);
        captain_desktop::app::shell::install(cx);
        shell
    });
    let mut frame = None;
    let handle = cx.open_window(
        size(px(width), px(820.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| Frame::new(window, cx));
            frame = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    TestApp {
        handle,
        frame: frame.expect("the window ran its builder"),
        store: shell.store,
    }
}

impl TestApp {
    /// Runs `f` against the window after a fresh frame, then lets effects settle.
    pub fn window<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        let out = cx
            .update_window(self.handle.into(), |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .expect("window open");
        cx.run_until_parked();
        out
    }

    pub fn route(&self, cx: &mut TestAppContext) -> Route {
        cx.update(|cx| nav::navigator(cx).read(cx).current().clone())
    }

    pub fn go(&self, cx: &mut TestAppContext, to: Route) {
        cx.update(|cx| nav::go(to, cx));
        cx.run_until_parked();
    }

    pub fn set_data(&self, cx: &mut TestAppContext, data: Data) {
        cx.update(|cx| self.store.update(cx, |s, cx| s.set_data(data, cx)));
        cx.run_until_parked();
    }

    pub fn calls(&self, cx: &mut TestAppContext) -> Vec<FakeCall> {
        cx.update(|cx| self.store.read(cx).fake_calls())
    }
}

/// Lets `ms` go by in short steps: a timer that starts again after each of its own needs them.
pub fn wait(cx: &mut TestAppContext, ms: u64) {
    for _ in 0..ms / 50 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
    }
}

/// The second half of a double click on `id`, for a test that lets the first half take effect.
pub fn second_click(window: &mut Window, id: &'static str, cx: &mut gpui_kit::App) {
    let position = window.find(id).bounds().center();
    let (button, modifiers, click_count) = (MouseButton::Left, window.modifiers(), 2);
    window.dispatch_event(
        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        }),
        cx,
    );
}

/// Clicks the element whose accessibility label is `label` (menu items have no ids).
pub fn click_label(window: &mut Window, label: &str, cx: &mut gpui_kit::App) {
    let at = window.find_by_label(label).bounds().center();
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

pub fn node(id: &str, parent: Option<&str>, title: &str, state: &str) -> Node {
    Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        display_state: state.into(),
        ..Node::default()
    }
}

/// A small connected tree: one main task with two children, one ask waiting on the person.
pub fn sample() -> Data {
    Data {
        nodes: vec![
            node("t_root", None, "重写登录流程", "running"),
            node("t_a", Some("t_root"), "加重试", "running"),
            node("t_b", Some("t_root"), "写测试", "todo"),
        ],
        loose_asks: vec![Ask {
            id: "a_1".into(),
            task_id: Some("t_a".into()),
            kind: "permission".into(),
            body: "允许运行 cargo test？".into(),
            state: "open".into(),
            ..Ask::default()
        }],
        connected: true,
        loaded: true,
        ..Data::default()
    }
}

/// "打开浏览器" ran on `task`: with this machine's `browser.headed` on, `browser.open` went to the
/// daemon; off (CI), the notice says how to turn it on. Either way the notice `notice_id` says so.
pub fn assert_browser_opened(
    app: &TestApp,
    notice_id: &'static str,
    task: &str,
    cx: &mut TestAppContext,
) {
    let label = app.window(cx, |w, _| w.find(notice_id).label().map(str::to_owned));
    let label = label.expect("a notice");
    if label == "浏览器已打开" {
        let calls = app.calls(cx);
        let last = calls.last().expect("a call");
        assert_eq!(last.method, "browser.open");
        assert_eq!(last.params["taskId"], task);
    } else {
        assert!(label.contains("browser.headed"), "{label}");
    }
}
