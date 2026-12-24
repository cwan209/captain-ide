//! Keeps [`Data::checking`] current: how long each check has run and what it is at, for the line
//! under the task's title. A check ran 21 minutes and all it said was "Checking" (Luke 12/24).

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::CallOptions;
use gpui_kit::{Context, Entity, Task};
use serde_json::{Value, json};

use super::commands::{Check, State, checks};
use super::draw::now;
use super::entries::verifier_of;
use super::log::{Item, Log};
use crate::store::Store;
use crate::store::live::Reply;
use crate::store::model::{CheckNow, Data, Node, unix_seconds};
use crate::views::status::Status;

const EVERY: Duration = Duration::from_secs(3);
/// A command is named once it runs this long: the short ones would only flicker by.
const LONG: i64 = 5;
const PIECE: u64 = 1024 * 1024;

/// What the last looks saw of one verifier.
#[derive(Debug, Default)]
struct Seen {
    log: Log,
    offset: u64,
    /// When the commands before it began.
    began: Option<i64>,
    asked: bool,
}

#[derive(Debug)]
pub struct Watch {
    store: Entity<Store>,
    seen: HashMap<String, Seen>,
    _looking: Task<()>,
}

/// One question to the daemon, and whose answer it is.
enum Ask {
    Commands { task: String },
    Began { run: String },
    Log { run: String },
}

impl Watch {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let looking = cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this, cx| this.ask(cx)) else {
                    return;
                };
                let mut answers = Vec::with_capacity(asked.len());
                for (ask, reply) in asked {
                    answers.push((ask, reply.await));
                }
                if this.update(cx, |this, cx| this.got(answers, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
            }
        });
        Self {
            store,
            seen: HashMap::new(),
            _looking: looking,
        }
    }

    fn ask(&mut self, cx: &Context<Self>) -> Vec<(Ask, Task<Reply>)> {
        let store = self.store.read(cx);
        let data = store.data();
        let mut out = Vec::new();
        if !data.connected {
            return out;
        }
        let mut call = |ask: Ask, method: &str, params: &Value| {
            let reply = store.call(method, params, &CallOptions::default(), cx);
            out.push((ask, reply));
        };
        let mut live = Vec::new();
        for n in (data.nodes.iter()).filter(|n| n.intent == "verify" || may_be_checked(data, n)) {
            let task = n.id.clone();
            let Some(run) = verifier_of(data, &n.id).map(|r| r.id.clone()) else {
                let params = json!({"taskId": task});
                call(Ask::Commands { task }, "verdict.checks", &params);
                continue;
            };
            live.push(run.clone());
            let seen = self.seen.entry(run.clone()).or_default();
            let params = json!({"id": run, "offset": seen.offset, "limit": PIECE});
            call(Ask::Log { run: run.clone() }, "run.log", &params);
            if !std::mem::replace(&mut seen.asked, true) {
                let params = json!({"taskId": task, "runId": run});
                call(Ask::Began { run }, "verdict.checks", &params);
            }
        }
        self.seen.retain(|run, _| live.contains(run));
        out
    }

    fn got(&mut self, answers: Vec<(Ask, Reply)>, cx: &mut Context<Self>) {
        let now = now();
        let mut all = HashMap::new();
        for (ask, reply) in answers {
            match ask {
                Ask::Commands { task } => {
                    let commands = checks(&reply).unwrap_or_default();
                    let Some(began) = commands.first().and_then(Check::began) else {
                        continue;
                    };
                    let running = commands.iter().find(|c| c.state == State::Running);
                    let handed_over = |n: &Node| n.intent == "verify";
                    let known = self.store.read(cx).data().node(&task);
                    // Else these are the commands of the check that failed.
                    if running.is_none() && !known.is_some_and(handed_over) {
                        continue;
                    }
                    let at = running.and_then(|c| Some((c.command.clone(), c.began()?)));
                    all.insert(task, check_now(began, at, now));
                }
                Ask::Began { run } => {
                    let commands = checks(&reply).unwrap_or_default();
                    if let Some(seen) = self.seen.get_mut(&run) {
                        seen.began = commands.first().and_then(Check::began);
                    }
                }
                Ask::Log { run } => {
                    if let Some(seen) = self.seen.get_mut(&run) {
                        seen.read(&reply);
                    }
                }
            }
        }
        self.store.update(cx, |s, cx| {
            all.extend(self.verifiers(s.data(), now));
            s.set_checking(all, cx);
        });
    }

    fn verifiers<'a>(
        &'a self,
        data: &'a Data,
        now: i64,
    ) -> impl Iterator<Item = (String, CheckNow)> + 'a {
        self.seen.iter().filter_map(move |(id, seen)| {
            let run = data.runs.get(id)?;
            let started = run.created_at.as_deref().and_then(unix_seconds)?;
            let at = seen.log.items.last().and_then(|i| match i {
                Item::Step(s) if s.ok.is_none() && !s.is_verdict() => {
                    let what = s.reason().or_else(|| s.what.lines().next())?;
                    Some((what.to_owned(), s.start?))
                }
                _ => None,
            });
            let began = seen.began.unwrap_or(started);
            Some((run.task_id.clone()?, check_now(began, at, now)))
        })
    }
}

/// Whether the last check of `n` failed and may have been started again: the daemon tells nobody of
/// it before its commands have ended. "Not running", it said for as long (12/24).
fn may_be_checked(d: &Data, n: &Node) -> bool {
    let failed = n.verdict.as_ref().is_some_and(|v| v.result != "pass");
    failed && n.intent == "todo" && !matches!(Status::of(d, n), Status::NeedsYou | Status::Running)
}

impl Seen {
    fn read(&mut self, reply: &Reply) {
        let Ok(piece) = reply else { return };
        let number = |key: &str| piece.get(key).and_then(Value::as_u64);
        let bytes = piece.get("data").and_then(Value::as_str);
        let bytes = bytes.and_then(|d| STANDARD.decode(d).ok());
        let (Some(bytes), Some(next)) = (bytes, number("nextOffset")) else {
            return;
        };
        if number("offset") != Some(self.offset) {
            // Shorter than what was read: the log began anew.
            (self.log, self.offset) = (Log::default(), 0);
            return;
        }
        self.log.push(&bytes);
        self.offset = next;
    }
}

/// In whole minutes, so that the line is drawn again once a minute and not at every look.
fn check_now(began: i64, at: Option<(String, i64)>, now: i64) -> CheckNow {
    let at = at.filter(|(_, since)| now - since >= LONG);
    CheckNow {
        minutes: (now - began).max(0) / 60,
        at: at.map(|(what, since)| (what, (now - since) / 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_command_is_not_named() {
        let at = |since| check_now(0, Some(("make".into(), since)), 200).at;
        assert_eq!(at(198), None);
        assert_eq!(at(70), Some(("make".into(), 2)));
        assert_eq!(check_now(0, None, 200).minutes, 3);
    }
}
