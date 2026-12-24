//! Answers just given. One press answers a card; the answer goes out at once and the card goes with
//! it, ahead of the daemon's word. When it does not go through, the card comes back with what was
//! written on it. Kept in the app: every place that shows or counts cards has to agree.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use captain_client::CallOptions;
use captain_protocol::ErrorCode;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EntityId, Global, Task};

use super::card::{Card, Send, TextKind};
use super::view::kept_as;
use crate::app::{nav, strip};
use crate::store::model::Data;
use crate::t;
use crate::ui::kept;
use crate::views::failed;

/// A sent answer's card comes back when the daemon still has the ask open after this long.
const CLOSES_WITHIN: Duration = Duration::from_secs(5);
/// A press this soon after an answer was the second half of it, not one for the next card.
const SETTLE: Duration = Duration::from_millis(500);
/// A press this soon after another card came under the pointer by itself was meant for the one that
/// was there: nobody reads a new question faster.
const READS: Duration = Duration::from_secs(1);
#[derive(Debug, Default)]
pub struct Answers {
    /// Asks whose card is off the screen though the daemon has them open.
    away: HashSet<String>,
    /// The card whose answer last failed, with the box its words were in. One answered elsewhere
    /// meanwhile comes back for its words alone.
    pub back: Option<(Card, Option<TextKind>)>,
    /// Counts what came back, so that each list of cards turns to it once.
    pub backs: usize,
    /// The card a page asked for, and how many times one was.
    pub wanted: String,
    pub wants: usize,
    /// Asks whose cards a PR strip has in its own lines, by strip: pages stay alive once opened,
    /// and strips that wrote one shared list would answer each other for ever.
    in_strip: HashMap<EntityId, HashSet<String>>,
    /// Until when a press is not one for the card it lands on.
    until: Option<Instant>,
    /// Asks whose answer failed, and the failure in the strip.
    failures: HashMap<String, usize>,
}

struct Handle(Entity<Answers>);

impl Global for Handle {}

pub fn answers(cx: &mut App) -> Entity<Answers> {
    if let Some(h) = cx.try_global::<Handle>() {
        return h.0.clone();
    }
    let new = cx.new(|_| Answers::default());
    cx.set_global(Handle(new.clone()));
    new
}

/// Opens the card of ask `id`, in the tray beside the page the person is on.
pub fn show(id: &str, cx: &mut App) {
    answers(cx).update(cx, |a, cx| {
        id.clone_into(&mut a.wanted);
        a.wants += 1;
        cx.notify();
    });
}

/// Ask `id` was answered here and its card is gone.
#[must_use]
pub fn is_away(id: &str, cx: &App) -> bool {
    cx.try_global::<Handle>()
        .is_some_and(|h| h.0.read(cx).away.contains(id))
}

/// The PR strip `strip` has the cards of asks `ids`, and no others.
pub fn in_strip(strip: EntityId, ids: impl IntoIterator<Item = String>, cx: &mut App) {
    let ids: HashSet<String> = ids.into_iter().collect();
    let answers = answers(cx);
    let had = answers.read(cx).in_strip.get(&strip);
    if had.map_or(ids.is_empty(), |had| *had == ids) {
        return;
    }
    answers.update(cx, |a, cx| {
        if ids.is_empty() {
            a.in_strip.remove(&strip);
        } else {
            a.in_strip.insert(strip, ids);
        }
        cx.notify();
    });
}

/// The page's own list leaves the card of ask `id` out: its PR strip has it.
#[must_use]
pub fn is_in_strip(id: &str, cx: &App) -> bool {
    cx.try_global::<Handle>()
        .is_some_and(|h| h.0.read(cx).in_strip.values().any(|ids| ids.contains(id)))
}

/// How many asks wait on the person, without those just answered.
#[must_use]
pub fn waiting(d: &Data, cx: &App) -> usize {
    d.asks().filter(|a| !is_away(&a.id, cx)).count()
}

/// The cards moved a moment ago: another one is where this press is.
pub fn settling(cx: &App) -> bool {
    let until = cx.try_global::<Handle>().and_then(|h| h.0.read(cx).until);
    until.is_some_and(|at| cx.background_executor().now() < at)
}

/// The cards moved, and not because the person answered one here.
pub fn moved(cx: &mut App) {
    let until = cx.background_executor().now() + READS;
    answers(cx).update(cx, |a, _| a.until = Some(until));
}

/// Answers `card` with `send`. `kind` is the box the person wrote in: its words stay kept until they
/// went through.
pub fn answer(card: &Card, send: Send, kind: Option<TextKind>, cx: &mut App) {
    let id = card.ask_id.clone();
    let until = cx.background_executor().now() + SETTLE;
    answers(cx).update(cx, |a, cx| {
        a.away.insert(id);
        a.until = Some(until);
        cx.notify();
    });
    let task = deliver(card.clone(), send, kind, cx);
    strip::send(task, cx);
}

/// Puts `card` back in front, with its box open when words were written in it.
fn bring_back(card: Card, kind: Option<TextKind>, cx: &mut App) {
    answers(cx).update(cx, |a, cx| {
        a.away.remove(&card.ask_id);
        a.back = Some((card, kind));
        a.backs += 1;
        a.until = None;
        cx.notify();
    });
}

fn deliver(card: Card, send: Send, kind: Option<TextKind>, cx: &mut App) -> Task<()> {
    let id = card.ask_id.clone();
    let store = nav::store(cx);
    let opts = CallOptions {
        confirmed: send.call.confirmed,
        ..CallOptions::default()
    };
    let reply = store
        .read(cx)
        .call(send.call.method, &send.call.params, &opts, cx);
    cx.spawn(async move |cx| {
        if let Err(e) = reply.await {
            cx.update(|cx| {
                let open = store.read(cx).data().all_asks().any(|a| a.id == id);
                // The daemon may refuse it before its news of the closed ask gets here.
                let closed =
                    e.code() == ErrorCode::Conflict && e.to_string().contains(" is already ");
                if closed || !open {
                    return answered_elsewhere(card, kind, cx);
                }
                let said = strip::failed_until(failed(&send.label, &e), cx);
                answers(cx).update(cx, |a, _| a.failures.insert(id, said));
                bring_back(card, kind, cx);
            });
            return;
        }
        let after = cx.update(|cx| {
            if let Some(said) = answers(cx).update(cx, |a, _| a.failures.remove(&id)) {
                strip::over(said, cx);
            }
            if let Some(kind) = kind {
                kept::forget(&kept_as(&id, kind), cx);
            }
            // The ask the call settled: nothing more to say about it.
            send.after.map(|c| {
                store
                    .read(cx)
                    .call(c.method, &c.params, &CallOptions::default(), cx)
            })
        });
        // Not part of the answer: the app must not wait for it at quit.
        cx.spawn(async move |cx| {
            cx.background_executor().timer(CLOSES_WITHIN).await;
            cx.update(|cx| {
                answers(cx).update(cx, |a, cx| {
                    a.away.remove(&id);
                    cx.notify();
                });
            });
        })
        .detach();
        if let Some(after) = after {
            let _ = after.await;
        }
    })
}

/// The ask was closed before its answer got to the daemon: say so, and leave what was written where its card
/// was (`super::left`).
fn answered_elsewhere(card: Card, kind: Option<TextKind>, cx: &mut App) {
    let written = kind.is_some_and(|kind| kept::has(&kept_as(&card.ask_id, kind), cx));
    if !written {
        return strip::say(
            t!(
                "这张卡片已经在别处处理了，你的选择没有送出。",
                "This card was answered elsewhere; your choice was not sent."
            ),
            cx,
        );
    }
    strip::failed(
        t!(
            "这张卡片已经在别处处理了，你写的没有送出，留在「等你处理」里。",
            "This card was answered elsewhere. Your words were not sent; they are under Needs you."
        ),
        cx,
    );
    bring_back(card, kind, cx);
}
