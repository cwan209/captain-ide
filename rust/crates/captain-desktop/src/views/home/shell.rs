//! The person's own terminal on Home (Luke 12/22: "主页还需要一个正常的terminal"): their login shell
//! in a dock along the bottom, opened and closed with Control-backtick or a click on its bar.
//!
//! The shell runs on a pty of the app's own, not the daemon's. It has the person's rights, with no
//! cards and no sandbox, so no agent may type into it or read it: the daemon does not know it
//! exists, and there is no `capi` command, method or log that reaches it. The cost: quitting the
//! app ends it, as with any terminal app. A daemon restart does not touch it.
//!
//! The dock is one entity for the whole app ([`dock`]): closing it, going to another page or
//! switching the language only hides it, and what runs in it goes on.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EntityId, EventEmitter, Global, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, SharedString, Subscription, TestSupportExt as _, Window, div, px,
};

use super::shell_place::{self, File, Place};
use crate::app::nav;
use crate::app::routes::Route;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::term::split::Axis;
use crate::term::splits::TermSplits;
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts};
use crate::{t, tf};

/// The same on macOS and Linux, as in VS Code.
pub const KEY: &str = "ctrl-`";

/// The dock closed with the keyboard in it: Home gives the keys to Captain's box.
#[derive(Debug)]
pub struct Closed;

#[allow(missing_debug_implementations)] // holds entities
pub struct Dock {
    place: Place,
    /// The shells, from the first time the dock opens until the last one exits.
    splits: Option<Entity<TermSplits>>,
    /// One per shell, to notice its exit.
    watched: HashMap<EntityId, Subscription>,
    /// The shell last typed in: it gets the keys when the dock opens again. By id, for a pane that
    /// is held on to does not end its program.
    last: Option<EntityId>,
    /// Where the pointer took the top edge, and the height then.
    drag: Option<(f32, f32)>,
}

impl EventEmitter<Closed> for Dock {}

struct Kept(Entity<Dock>);

impl Global for Kept {}

/// The app's one dock, made on first use.
pub fn dock(cx: &mut App) -> Entity<Dock> {
    if let Some(kept) = cx.try_global::<Kept>() {
        return kept.0.clone();
    }
    let place = cx
        .try_global::<File>()
        .map_or_else(Place::default, |f| shell_place::load(&f.0));
    let dock = cx.new(|_| Dock {
        place,
        splits: None,
        watched: HashMap::new(),
        last: None,
        drag: None,
    });
    cx.set_global(Kept(dock.clone()));
    dock
}

/// The key, from anywhere: on Home it opens or closes the dock, elsewhere it goes Home and opens it.
pub fn toggle(window: &mut Window, cx: &mut App) {
    let home = *nav::navigator(cx).read(cx).current() == Route::Home;
    nav::go(Route::Home, cx);
    // Coming back to Home focuses the cards; the terminal takes the keys after that.
    window.defer(cx, move |window, cx| {
        dock(cx).update(cx, |d, cx| {
            if home && d.place.open {
                d.close(window, cx);
            } else {
                d.open(window, cx);
            }
        });
    });
}

/// The person's login shell: it reads their profile, so PATH and aliases are those of their other
/// terminals (an app started from the Dock inherits next to nothing).
fn argv() -> Vec<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
    vec![shell, "-l".to_owned()]
}

fn new_pane(dir: Option<PathBuf>, cx: &mut App) -> Entity<TermPane> {
    let store = nav::store(cx);
    // A fake store (tests) starts no program: its scheduler refuses a pty's threads.
    let connect: Connect = if store.read(cx).is_live() {
        let dir = dir.or_else(|| std::env::var_os("HOME").map(Into::into));
        Box::new(move |cols, rows| Source::shell(&argv(), dir, cols, rows))
    } else {
        Box::new(|_, _| Ok(Source::fed()))
    };
    cx.new(|cx| {
        let pane = TermPane::new(t!("终端", "Terminal").into(), connect, cx).taking_files();
        pane.shared.borrow_mut().own = true;
        pane.with_roots(open_path::captain_roots)
    })
}

impl Dock {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.place.open
    }

    /// The shells in reading order; none before the dock first opens.
    #[must_use]
    pub fn panes(&self, cx: &App) -> Vec<Entity<TermPane>> {
        self.splits
            .as_ref()
            .map(|s| s.read(cx).panes())
            .unwrap_or_default()
    }

    /// How many shells are running a program now.
    #[must_use]
    pub fn running(&self, cx: &App) -> usize {
        let panes = self.panes(cx);
        panes.iter().filter(|p| p.read(cx).runs_something()).count()
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_open(true, cx);
        self.start(window, cx);
        let panes = self.panes(cx);
        let last = panes.iter().find(|p| Some(p.entity_id()) == self.last);
        if let Some(pane) = last.or_else(|| panes.first()) {
            let focus = pane.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_where_keys_go(window, cx);
        let typing = self.has_keys(window, cx);
        self.set_open(false, cx);
        if typing {
            cx.emit(Closed);
        }
    }

    fn look_where_keys_go(&mut self, window: &Window, cx: &App) {
        let mut panes = self.panes(cx).into_iter();
        let on = panes.find(|p| p.read(cx).focus_handle().contains_focused(window, cx));
        if let Some(pane) = on {
            self.last = Some(pane.entity_id());
        }
    }

    /// The person is typing in one of the shells.
    #[must_use]
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.panes(cx)
            .iter()
            .any(|p| p.read(cx).focus_handle().contains_focused(window, cx))
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.place.open = open;
        self.save(cx);
        cx.notify();
    }

    fn save(&self, cx: &App) {
        if let Some(f) = cx.try_global::<File>() {
            shell_place::save(&f.0, &self.place);
        }
    }

    /// Captain's folder, or the one it had last while the daemon has not said.
    pub fn folder(&mut self, cx: &App) -> Option<PathBuf> {
        if let Some(now) = open_path::captain_dir(cx)
            && self.place.dir.as_ref() != Some(&now)
        {
            self.place.dir = Some(now);
            self.save(cx);
        }
        self.place.dir.clone()
    }

    /// Starts a shell if none runs; one that failed to start is replaced.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes(cx).iter().any(|p| !p.read(cx).ended()) {
            return;
        }
        self.watched.clear();
        let first = new_pane(self.folder(cx), cx);
        self.watch(&first, window, cx);
        let me = cx.weak_entity();
        self.splits = Some(cx.new(|_| {
            TermSplits::new(first).with_factory(Box::new(move |window, cx| {
                let dir = me.update(cx, |d, cx| d.folder(cx)).ok()?;
                let pane = new_pane(dir, cx);
                me.update(cx, |d, cx| d.watch(&pane, window, cx)).ok()?;
                Some(pane)
            }))
        }));
    }

    fn watch(&mut self, pane: &Entity<TermPane>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.observe_in(pane, window, |this, pane, window, cx| {
            // One that ended before a key was typed failed to start: its last words stay to read.
            let gone = {
                let p = pane.read(cx);
                p.ended() && p.shared.borrow().typed
            };
            if gone && this.watched.remove(&pane.entity_id()).is_some() {
                this.exited(&pane, window, cx);
            }
        });
        self.watched.insert(pane.entity_id(), sub);
    }

    /// `exit` in a shell takes its pane away, and the last one closes the dock.
    fn exited(&mut self, pane: &Entity<TermPane>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(splits) = self.splits.clone() else {
            return;
        };
        if !splits.update(cx, |s, cx| s.close(pane, window, cx)) {
            self.close(window, cx);
            self.splits = None;
        }
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(splits) = self.splits.clone() else {
            return;
        };
        let pane = new_pane(self.folder(cx), cx);
        self.watch(&pane, window, cx);
        splits.update(cx, |s, cx| s.split(axis, pane, window, cx));
    }

    /// ⌘W with one shell left hides the dock: it must not end what runs there.
    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.look_where_keys_go(window, cx);
        let k = &ev.keystroke;
        if k.modifiers.platform && k.key == "w" && self.panes(cx).len() == 1 {
            cx.stop_propagation();
            self.close(window, cx);
        }
    }

    /// Follows the pointer that took the top edge. Home calls it, so the pointer may outrun the
    /// thin edge.
    pub fn drag_to(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((from, height)) = self.drag else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            // Let go outside the window.
            self.drop_edge(cx);
            return;
        }
        self.place.height = height + from - f32::from(ev.position.y);
        cx.notify();
    }

    pub fn drop_edge(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save(cx);
            cx.notify();
        }
    }

    fn edge(&self, height: f32, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("home-shell-edge")
            .test_support()
            .aria_label(t!("拖动调整终端高度", "Drag to resize the terminal"))
            .absolute()
            .top(px(-3.))
            .left_0()
            .right_0()
            .h(px(6.))
            .cursor_row_resize()
            .when(self.drag.is_some(), |d| d.bg(Tone::Focus.hsla(cx)))
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.drag = Some((f32::from(ev.position.y), height));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let open = self.place.open;
        let shells = self.panes(cx).len();
        // Hidden, not ended: whoever left a server running there finds it again.
        let note = (!open && shells > 0).then(|| tf!("{shells} 个还开着", "{shells} still open"));
        let label = match &note {
            Some(n) => format!("{} · {n}", t!("终端", "Terminal")),
            None => t!("终端", "Terminal").to_owned(),
        };
        h_flex()
            .id("home-shell-bar")
            .test_support()
            .aria_label(SharedString::from(label))
            .flex_none()
            .w_full()
            .px_3()
            .py_1()
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .on_click(|_, window, cx| toggle(window, cx))
            .child(
                div()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(if open { "▾" } else { "▸" }),
            )
            .child(t!("终端", "Terminal"))
            .children(note.map(|n| div().text_color(Tone::Muted.hsla(cx)).child(n)))
            .child(div().flex_1())
            .when(open, |b| {
                b.child(parts::with_keys(
                    "home-shell-split-keys",
                    parts::secondary("home-shell-split", t!("分屏", "Split"), cx)
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.split(Axis::Row, window, cx);
                        })),
                    t!("再开一个终端", "Open another terminal"),
                    parts::key("cmd-d"),
                ))
            })
            .child(parts::with_keys(
                "home-shell-toggle-keys",
                parts::secondary(
                    "home-shell-toggle",
                    if open {
                        t!("收起", "Hide")
                    } else {
                        t!("打开", "Open")
                    },
                    cx,
                )
                .xsmall()
                .on_click(|_, window, cx| {
                    cx.stop_propagation();
                    toggle(window, cx);
                }),
                if open {
                    t!("收起，里面的程序继续跑", "Hide it; what runs there goes on")
                } else {
                    t!("打开你自己的终端", "Open your own terminal")
                },
                parts::key(KEY),
            ))
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.place.open && self.splits.is_none() {
            // Left open at the last quit. It does not take the keys: nobody asked for it just now.
            self.start(window, cx);
        }
        let height = shell_place::fit(self.place.height, f32::from(window.viewport_size().height));
        v_flex()
            .id("home-shell")
            .test_support()
            .relative()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Background.hsla(cx))
            .child(self.bar(cx))
            .when(self.place.open, |d| {
                d.h(px(height))
                    .capture_key_down(cx.listener(Self::key_down))
                    .children(
                        self.splits
                            .clone()
                            .map(|s| div().flex_1().min_h_0().pl_2().child(s)),
                    )
                    .child(self.edge(height, cx))
            })
    }
}
