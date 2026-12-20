//! Sends a menu action's calls through the store, one after another, for any page that shows the
//! task menu (task page, tree diagram). The rules are [`super::sequence::Sequence`]'s.

use captain_client::CallOptions;
use gpui_kit::{App, Entity, Task};

use super::menu::calls::Call;
use super::sequence::{Sequence, Step};
use crate::store::Store;
use crate::ui::tone::Tone;

/// Resolves to the notice to show: the last success text in muted grey, or the failure as
/// needs-you red; `None` when there is nothing to say.
pub fn run(store: &Entity<Store>, calls: Vec<Call>, cx: &mut App) -> Task<Option<(String, Tone)>> {
    let store = store.clone();
    cx.spawn(async move |cx| {
        let mut seq = Sequence::new(calls);
        loop {
            let call = seq.next()?.clone();
            let opts = CallOptions {
                confirmed: call.confirmed,
                dry_run: call.dry_run,
                ..CallOptions::default()
            };
            let task = store.update(cx, |s, cx| s.call(call.method, &call.params, &opts, cx));
            let reply = task.await;
            let (text, tone) = match seq.answer(reply.as_ref().map(|_| ())) {
                Step::More => continue,
                Step::Done(text) => (text, Tone::Muted),
                Step::Failed(text) => (text, Tone::NeedsYou),
            };
            return (!text.is_empty()).then_some((text, tone));
        }
    })
}
