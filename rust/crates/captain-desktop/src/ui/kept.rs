//! Unsent text that outlives its page. Switching the language builds every page again, and the
//! frame drops the pages visited longest ago; both threw away what was half written (exploratory
//! test 12/22). A box with a key gets its words back when it is built again.
//!
//! Words also outlive the app, in one file in Captain's home: quitting lost a half-edited wiki page
//! without a question (exploratory test 12/23). Other values are kept in memory only.

use std::any::Any;
use std::collections::HashMap;
use std::path::Path;

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{App, Context, Entity, Global, Subscription, Window};

use super::draft;

const FILE: &str = "desktop-unsent.json";

/// The words of a card or page that is gone are never asked for again: past this many, the ones
/// written longest ago go.
const MOST: usize = 50;

#[derive(Default)]
struct Kept {
    /// By key, last written last. `None` until the file was read.
    words: Option<Vec<(String, String)>>,
    others: HashMap<String, Box<dyn Any>>,
}

impl Global for Kept {}

fn read(file: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(file).ok();
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Puts `text` last under `key`, or takes the key out.
fn set(words: &mut Vec<(String, String)>, key: &str, text: Option<String>) {
    words.retain(|(k, _)| k != key);
    words.extend(text.map(|t| (key.to_owned(), t)));
    let over = words.len().saturating_sub(MOST);
    words.drain(..over);
}

fn words(cx: &mut App) -> &mut Vec<(String, String)> {
    if cx.default_global::<Kept>().words.is_none() {
        let read = draft::in_home(FILE, cx).map(|f| read(&f));
        cx.default_global::<Kept>().words = Some(read.unwrap_or_default());
    }
    cx.default_global::<Kept>().words.get_or_insert_default()
}

/// Reads the file, so that `has` and `under` know what is in it.
pub(super) fn load(cx: &mut App) {
    cx.default_global::<Kept>().words = None;
    words(cx);
}

/// Here and in the file. Only `key` changes there: a second app open on this home may have written
/// others since.
fn change(key: &str, text: Option<String>, cx: &mut App) {
    if let Some(file) = draft::in_home(FILE, cx) {
        let mut all = read(&file);
        set(&mut all, key, text.clone());
        draft::write(&file, &all);
    }
    set(words(cx), key, text);
}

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
/// was, which variant. A `String` is kept on disk too.
pub fn put<T: 'static>(key: &str, value: T, cx: &mut App) {
    let value: Box<dyn Any> = Box::new(value);
    let text = match value.downcast::<String>() {
        Ok(text) => *text,
        Err(other) => {
            let kept = &mut cx.default_global::<Kept>().others;
            kept.insert(key.to_owned(), other);
            return;
        }
    };
    // Moving the cursor asks too.
    if words(cx).iter().any(|(k, t)| k == key && *t == text) {
        return;
    }
    change(key, Some(text), cx);
}

/// What `put` kept.
pub fn get<T: Clone + 'static>(key: &str, cx: &mut App) -> Option<T> {
    if let Some((_, text)) = words(cx).iter().find(|(k, _)| k == key) {
        return (text as &dyn Any).downcast_ref::<T>().cloned();
    }
    let kept = &cx.default_global::<Kept>().others;
    kept.get(key)?.downcast_ref::<T>().cloned()
}

/// Something is written under `key`.
#[must_use]
pub fn has(key: &str, cx: &App) -> bool {
    cx.try_global::<Kept>().is_some_and(|k| {
        k.others.contains_key(key) || k.words.iter().flatten().any(|(k, _)| k == key)
    })
}

/// The words kept under every key that begins with `prefix`.
pub fn under<'a>(prefix: &'a str, cx: &'a App) -> impl Iterator<Item = &'a str> {
    let words = cx
        .try_global::<Kept>()
        .into_iter()
        .flat_map(|k| k.words.iter().flatten());
    words
        .filter(move |(k, _)| k.starts_with(prefix))
        .map(|(_, t)| t.as_str())
}

/// The words under `key` were sent or dropped, and their box goes without being emptied.
pub fn forget(key: &str, cx: &mut App) {
    cx.default_global::<Kept>().others.remove(key);
    if words(cx).iter().any(|(k, _)| k == key) {
        change(key, None, cx);
    }
}
