//! How many lessons wait for the person, for the sidebar. They are no cards, so without a number
//! nothing said that there were any (real run, 12/24).

use captain_client::CallOptions;
use gpui_kit::{App, Global};
use serde_json::json;

use super::model::{Lesson, parse_list};
use crate::app::nav;

#[derive(Debug, Default)]
pub struct Waiting(usize);

impl Global for Waiting {}

#[must_use]
pub fn count(cx: &App) -> usize {
    cx.try_global::<Waiting>().map_or(0, |w| w.0)
}

/// Takes the number from a list just read.
pub fn seen(items: &[Lesson], cx: &mut App) {
    let n = items.iter().filter(|l| l.waits()).count();
    if n != count(cx) {
        cx.set_global(Waiting(n));
    }
}

pub fn load(cx: &mut App) {
    let all = json!({});
    let task = nav::store(cx)
        .read(cx)
        .call("lesson.list", &all, &CallOptions::default(), cx);
    cx.spawn(async move |cx| {
        // An older daemon has none; the shelf itself says what went wrong.
        if let Ok(items) = task.await.and_then(parse_list) {
            cx.update(|cx| seen(&items, cx));
        }
    })
    .detach();
}
