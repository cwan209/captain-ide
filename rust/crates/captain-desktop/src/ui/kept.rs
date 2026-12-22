//! Unsent text that outlives its page. Switching the language builds every page again, and the
//! frame drops the pages visited longest ago; both threw away what was half written (exploratory
//! test 12/22). A box with a key gets its words back when it is built again. In memory only.

use std::any::Any;
use std::collections::HashMap;

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{App, Context, Entity, Global, Subscription, Window};

#[derive(Default)]
struct Kept(HashMap<String, Box<dyn Any>>);

impl Global for Kept {}

/// The two kinds of text box.
pub trait TextBox: Sized + 'static {
    fn text(&self) -> String;
    fn fill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>);
}

impl TextBox for InputState {
    fn text(&self) -> String {
        self.value().to_string()
    }

    fn fill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.len();
        self.set_value(text, window, cx);
        // Setting it puts the cursor in front.
        self.set_selections(vec![(end..end, false)], cx);
    }
}

impl TextBox for TextareaState {
    fn text(&self) -> String {
        self.value().to_string()
    }

    fn fill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.len();
        self.set_value(text, window, cx);
        self.set_selections(vec![(end..end, false)], cx);
    }
}

/// Gives a new box the words kept under `key`, and keeps what is written in it from now on. An
/// emptied box keeps nothing.
pub fn keep<T: TextBox>(
    key: String,
    input: &Entity<T>,
    window: &mut Window,
    cx: &mut App,
) -> Subscription {
    if let Some(text) = get::<String>(&key, cx) {
        input.update(cx, |s, cx| s.fill(text, window, cx));
    }
    cx.observe(input, move |input, cx| {
        let now = input.read(cx).text();
        if now.trim().is_empty() {
            forget(&key, cx);
        } else {
            put(&key, now, cx);
        }
    })
}

/// Keeps `value` under `key`, for a box that needs more than its text to open again: which cell it
/// was, which variant.
pub fn put<T: 'static>(key: &str, value: T, cx: &mut App) {
    let kept = &mut cx.default_global::<Kept>().0;
    kept.insert(key.to_owned(), Box::new(value));
}

/// What `put` kept.
pub fn get<T: Clone + 'static>(key: &str, cx: &mut App) -> Option<T> {
    let kept = &cx.default_global::<Kept>().0;
    kept.get(key)?.downcast_ref::<T>().cloned()
}

/// Something is written under `key`.
#[must_use]
pub fn has(key: &str, cx: &App) -> bool {
    cx.try_global::<Kept>()
        .is_some_and(|k| k.0.contains_key(key))
}

/// The words under `key` were sent or dropped, and their box goes without being emptied.
pub fn forget(key: &str, cx: &mut App) {
    cx.default_global::<Kept>().0.remove(key);
}
