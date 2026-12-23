//! Answers given and not sent yet. One press answers a card; it goes at once, and the strip holds
//! the answer for the moment in which 撤销 brings the card back (`app::strip`). Kept in the app: the
//! page the card stood on may be gone by the time the answer goes out, and every place that shows
//! or counts cards has to agree.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use captain_client::CallOptions;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, Task};

use super::card::{Card, Send, TextKind};
use super::view::kept_as;
use crate::app::{nav, strip};
use crate::store::model::Data;
use crate::ui::kept;
use crate::views::failed;
use crate::{t, tf};

/// A sent answer's card comes back when the daemon still has the ask open after this long.
const CLOSES_WITHIN: Duration = Duration::from_secs(5);
/// A press this soon after an answer was the second half of it, not one for the next card.
const SETTLE: Duration = Duration::from_millis(500);
/// Of a long answer, the strip shows this much.
const SAID: usize = 40;

#[derive(Debug, Default)]
pub struct Answers {
    /// Asks whose card is off the screen though the daemon has them open.
    away: HashSet<String>,
    /// The card last taken back or refused, with the box its words were in. One answered elsewhere
    /// meanwhile comes back for its words alone.
    pub back: Option<(Card, Option<TextKind>)>,
    /// Counts what came back, so that each list of cards turns to it once.
    pub backs: usize,
    /// The card a page asked for, and how many times one was.
    pub wanted: String,
    pub wants: usize,
    last: Option<Instant>,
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

/// How many asks wait on the person, without those just answered.
#[must_use]
pub fn waiting(d: &Data, cx: &App) -> usize {
    d.asks().filter(|a| !is_away(&a.id, cx)).count()
}

/// An answer was given a moment ago: the next card just moved to where this press is.
pub fn settling(cx: &App) -> bool {
    let last = cx.try_global::<Handle>().and_then(|h| h.0.read(cx).last);
    last.is_some_and(|at| cx.background_executor().now().duration_since(at) < SETTLE)
}

/// Answers `card` with `send`, unless the person takes it back in time. `said` is what they chose
/// or wrote, `kind` the box they wrote in: its words stay kept until they went through.
pub fn answer(card: &Card, said: &str, send: Send, kind: Option<TextKind>, cx: &mut App) {
    let id = card.ask_id.clone();
    let now = cx.background_executor().now();
    let shown = short(said);
    let text = match kind {
        Some(TextKind::Answer) => tf!(
            "已回答「{shown}」，3 秒后送出",
            "Answered “{shown}”; it goes out in 3 seconds"
        ),
        _ => tf!(
            "已选「{shown}」，3 秒后送出",
            "Chose “{shown}”; it goes out in 3 seconds"
        ),
    };
    answers(cx).update(cx, |a, cx| {
        a.away.insert(id);
        a.last = Some(now);
        cx.notify();
    });
    let (given, undone) = (card.clone(), card.clone());
    strip::hold(
        text,
        move |cx| deliver(given, send, kind, cx),
        move |cx| bring_back(undone, kind, cx),
        cx,
    );
}

fn short(said: &str) -> String {
    // It stands between 「」 itself.
    let said = said.replace('「', "『").replace('」', "』"); // lang: as-is
    let line = said.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= SAID && line.len() == said.trim().len() {
        return line.to_owned();
    }
    format!("{}…", line.chars().take(SAID).collect::<String>())
}

/// Puts `card` back in front, with its box open when words were written in it.
fn bring_back(card: Card, kind: Option<TextKind>, cx: &mut App) {
    answers(cx).update(cx, |a, cx| {
        a.away.remove(&card.ask_id);
        a.back = Some((card, kind));
        a.backs += 1;
        a.last = None;
        cx.notify();
    });
}

fn deliver(card: Card, send: Send, kind: Option<TextKind>, cx: &mut App) -> Task<()> {
    let id = card.ask_id.clone();
    let store = nav::store(cx);
    if !store.read(cx).data().all_asks().any(|a| a.id == id) {
        answered_elsewhere(card, kind, cx);
        return Task::ready(());
    }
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
                strip::failed(failed(&send.label, &e), cx);
                bring_back(card, kind, cx);
            });
            return;
        }
        let after = cx.update(|cx| {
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

/// The ask was closed while its answer was held: say so, and leave what was written where its card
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
