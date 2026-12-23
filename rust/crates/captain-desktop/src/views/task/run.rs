//! Sends a menu action's calls through the store, one after another, for any page that shows the
//! task menu. The rules are [`super::sequence::Sequence`]'s.

use captain_client::CallOptions;
use gpui_kit::{App, Entity, Task};

use super::leftovers::{self, Left};
use super::menu::calls::Call;
use super::prs;
use super::sequence::{Sequence, Step};
use super::still_ships::{self, StillShips};
use crate::store::Store;
use crate::ui::tone::Tone;

/// How the calls went.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The last success text in muted grey, or the failure as needs-you red.
    Notice(String, Tone),
    /// The daemon refused this call because it would lose uncommitted work: ask first
    /// (`leftovers_view::open`).
    Leftovers(Vec<Left>, Call),
    /// It worked (the text says what), but this call left changes behind that ship anyway
    /// (`still_ships_view::open`).
    Ships(String, StillShips, Call),
    /// Nothing to say.
    Quiet,
}

pub fn outcome(store: &Entity<Store>, calls: Vec<Call>, cx: &mut App) -> Task<Outcome> {
    let store = store.clone();
    cx.spawn(async move |cx| {
        // Read first: a deleted task has none any more.
        let mut open = String::new();
        if let Some(id) = calls.iter().find_map(prs::left_open_by) {
            let ask = prs::fetch(&id);
            let opts = CallOptions::default();
            let task = store.update(cx, |s, cx| s.call(ask.method, &ask.params, &opts, cx));
            // Unreadable: the call itself still goes ahead.
            open = task
                .await
                .map_or_else(|_| String::new(), |v| prs::still_open(&v));
        }
        let mut seq = Sequence::new(calls);
        loop {
            let Some(call) = seq.next().cloned() else {
                return Outcome::Quiet;
            };
            let opts = CallOptions {
                confirmed: call.confirmed,
                dry_run: call.dry_run,
                ..CallOptions::default()
            };
            let task = store.update(cx, |s, cx| s.call(call.method, &call.params, &opts, cx));
            let reply = task.await;
            if let Err(e) = &reply
                && let Some(left) = store.update(cx, |s, _| leftovers::of(e, s.data()))
            {
                return Outcome::Leftovers(left, call);
            }
            let (text, tone) = match seq.answer(reply.as_ref().map(|_| ())) {
                Step::More => continue,
                Step::Done(text) => (text + &open, Tone::Muted),
                Step::Failed(text) => (text, Tone::NeedsYou),
            };
            if tone == Tone::Muted
                && let Some(s) = reply.ok().as_ref().and_then(still_ships::of)
            {
                return Outcome::Ships(text, s, call);
            }
            return if text.is_empty() {
                Outcome::Quiet
            } else {
                Outcome::Notice(text, tone)
            };
        }
    })
}

/// [`outcome`] for calls that throw nothing away: the notice to show, if any.
pub fn run(store: &Entity<Store>, calls: Vec<Call>, cx: &mut App) -> Task<Option<(String, Tone)>> {
    let task = outcome(store, calls, cx);
    cx.spawn(async move |_| match task.await {
        Outcome::Notice(text, tone) => Some((text, tone)),
        Outcome::Ships(text, ..) => Some((text, Tone::Muted)),
        Outcome::Leftovers(_, call) => Some((leftovers::words(&call).title.into(), Tone::NeedsYou)),
        Outcome::Quiet => None,
    })
}
