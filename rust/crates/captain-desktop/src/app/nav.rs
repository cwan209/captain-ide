//! Where the window is, shared by every page: the [`Shell`] global holds the store and the
//! navigator, so a page calls `nav::go(Route::…, cx)` and `nav::store(cx)` without being handed
//! them. Home is ⌘0 everywhere; ⌘[ / ⌘] go back and forward.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    Action, App, AppContext as _, Context, Entity, EventEmitter, Global, KeyBinding, actions,
};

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

/// Emitted when a task's page closed by itself, because the task is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    pub title: String,
    /// The task it was put into, whose page is there instead.
    pub into: Option<String>,
    /// What the person was writing there, which was not saved.
    pub words: Option<String>,
}

#[derive(Debug, Default)]
pub struct Nav {
    history: History,
    /// The last move was the app's own.
    by_itself: bool,
}

impl EventEmitter<Moved> for Nav {}
impl EventEmitter<Gone> for Nav {}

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

    /// To `to`, because the open page's task is gone.
    pub fn gone(&mut self, task: Gone, to: Route, cx: &mut Context<Self>) {
        if self.history.replace(to) {
            self.moved(cx);
            self.by_itself = true;
        }
        cx.emit(task);
    }

    /// The person did not ask for this page, and may still be typing for the one before: the
    /// keyboard must not go to a box here, or the rest of a worker's message is sent to Captain.
    #[must_use]
    pub fn by_itself(&self) -> bool {
        self.by_itself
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

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.by_itself = false;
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
    // On Home it still hands the keyboard back to the chat box: after a card was answered by keys,
    // nothing else did (exploratory test 12/23: the words typed next were lost).
    on_page_key(cx, |_: &GoHome, cx| look(Route::Home, cx));
    on_page_key(cx, |_: &GoBack, cx| navigator(cx).update(cx, Nav::back));
    on_page_key(cx, |_: &GoForward, cx| {
        navigator(cx).update(cx, Nav::forward);
    });
    cx.bind_keys([
        KeyBinding::new(KEYS[0], GoHome, None),
        KeyBinding::new(KEYS[1], GoBack, None),
        KeyBinding::new(KEYS[2], GoForward, None),
    ]);
    super::tab_keys::install(cx);
    super::task_keys::install(cx);
    shell
}

/// Does `f`, which changes the page, unless a dialog waits for an answer.
pub fn unless_asking(cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
    super::main_window::show(cx);
    let front = cx.active_window().or_else(|| cx.windows().first().copied());
    // Deferred: a key that fired this is still being handled inside that window.
    cx.defer(move |cx| {
        let asked = front
            .and_then(|w| w.update(cx, |_, w, cx| w.has_active_dialog(cx)).ok())
            .unwrap_or(false);
        if !asked {
            f(cx);
        }
    });
}

/// Handles a key or menu item that changes the page. It does nothing while a dialog waits for an
/// answer: ⌘N put the new task's page behind the dialog and the cursor in its box, so what was
/// typed went there and Escape no longer closed the dialog (exploration, 12/23).
pub fn on_page_key<A: Action + Clone>(cx: &mut App, f: impl Fn(&A, &mut App) + 'static) {
    let f = Rc::new(f);
    cx.on_action(move |a: &A, cx| {
        let (a, f) = (a.clone(), Rc::clone(&f));
        unless_asking(cx, move |cx| f(&a, cx));
    });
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
