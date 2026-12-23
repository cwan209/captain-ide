//! Where the window is, shared by every page: the [`Shell`] global holds the store and the
//! navigator, so a page calls `nav::go(Route::…, cx)` and `nav::store(cx)` without being handed
//! them. Home is ⌘0 everywhere; ⌘[ / ⌘] go back and forward.

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, KeyBinding, actions};

use super::routes::{History, Route};
use crate::store::Store;

actions!(captain, [GoHome, GoBack, GoForward]);

/// ⌘ on macOS, Ctrl where the app is only built for tests: Home, back, forward.
#[cfg(target_os = "macos")]
pub const KEYS: [&str; 3] = ["cmd-0", "cmd-[", "cmd-]"];
#[cfg(not(target_os = "macos"))]
pub const KEYS: [&str; 3] = ["ctrl-0", "ctrl-[", "ctrl-]"];

/// Emitted when the current route changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved(pub Route);

#[derive(Debug, Default)]
pub struct Nav {
    history: History,
}

impl EventEmitter<Moved> for Nav {}

impl Nav {
    #[must_use]
    pub fn current(&self) -> &Route {
        self.history.current()
    }

    pub fn go(&mut self, to: Route, cx: &mut Context<Self>) {
        if self.history.go(to) {
            self.moved(cx);
        }
    }

    /// Goes to `to`, and tells its page to look again when it is open already.
    pub fn look(&mut self, to: Route, cx: &mut Context<Self>) {
        self.history.go(to);
        self.moved(cx);
    }

    /// See [`History::replace`].
    pub fn replace(&mut self, to: Route, cx: &mut Context<Self>) {
        if self.history.replace(to) {
            self.moved(cx);
        }
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.history.back() {
            self.moved(cx);
        }
    }

    pub fn forward(&mut self, cx: &mut Context<Self>) {
        if self.history.forward() {
            self.moved(cx);
        }
    }

    fn moved(&self, cx: &mut Context<Self>) {
        cx.emit(Moved(self.current().clone()));
        cx.notify();
    }
}

/// The app-wide handles. Set once per app (and per headless test) by [`install`].
#[derive(Debug, Clone)]
pub struct Shell {
    pub store: Entity<Store>,
    pub nav: Entity<Nav>,
}

impl Global for Shell {}

/// Makes the store `build` returns the app's store (`Store::live` or `Store::fake`), starts at
/// Home, binds the navigation keys.
pub fn install(build: impl FnOnce(&mut Context<Store>) -> Store, cx: &mut App) -> Shell {
    let shell = Shell {
        store: cx.new(build),
        nav: cx.new(|_| Nav::default()),
    };
    cx.set_global(shell.clone());
    // App-level, so they work whatever has focus (or nothing does).
    let nav = shell.nav.clone();
    cx.on_action(move |_: &GoHome, cx| nav.update(cx, |n, cx| n.go(Route::Home, cx)));
    let nav = shell.nav.clone();
    cx.on_action(move |_: &GoBack, cx| nav.update(cx, Nav::back));
    let nav = shell.nav.clone();
    cx.on_action(move |_: &GoForward, cx| nav.update(cx, Nav::forward));
    cx.bind_keys([
        KeyBinding::new(KEYS[0], GoHome, None),
        KeyBinding::new(KEYS[1], GoBack, None),
        KeyBinding::new(KEYS[2], GoForward, None),
    ]);
    super::tab_keys::install(cx);
    super::task_keys::install(cx);
    shell
}

/// The app's store. Panics only if [`install`] never ran, which every entry point does first.
#[must_use]
pub fn store(cx: &App) -> Entity<Store> {
    cx.global::<Shell>().store.clone()
}

#[must_use]
pub fn navigator(cx: &App) -> Entity<Nav> {
    cx.global::<Shell>().nav.clone()
}

pub fn go(to: Route, cx: &mut App) {
    navigator(cx).update(cx, |n, cx| n.go(to, cx));
}

/// [`Nav::look`] on the app's navigator.
pub fn look(to: Route, cx: &mut App) {
    navigator(cx).update(cx, |n, cx| n.look(to, cx));
}
