//! A pane whose daemon went away comes back by itself. A daemon restart closes every attach; the
//! app's Store reconnects within a second or two, but the pane held a dead socket and showed
//! "captaind 断开了" for good (Mac mini, 12/20). The run may also not survive the restart: the
//! daemon resumes the agent's session as a new run with `resumedFrom` set, so the pane follows
//! that chain to the run that is live now.

use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Connection, TermEvent};
use serde_json::{Value, json};

use super::source::Source;
use crate::{t, tf};

/// How long a pane keeps trying before it says the daemon is gone.
const GIVE_UP_AFTER: Duration = Duration::from_secs(300);

/// What the client says when the daemon closed an attach without an `ended` frame.
pub(super) const LOST: &str = "captaind 断开了"; // lang: as-is

/// Where to attach again: the run, the connection options, and whether keys take it over.
#[derive(Debug, Clone)]
pub struct Plan {
    pub opts: ClientOptions,
    pub run_id: String,
    pub take_over: bool,
}

/// The live run that `old` became: `old` itself if it is still live, else the newest run in its
/// `resumedFrom` chain that is. `runs` are the task's runs, `live` the ids of those running now.
#[must_use]
pub fn successor(runs: &[Value], live: &[String], old: &str) -> Option<String> {
    let mut cur = old.to_owned();
    let is_live = |id: &str| live.iter().any(|l| l == id);
    let mut found = is_live(old).then(|| old.to_owned());
    // Each hop moves to a run resumed from the current one; the bound stops a malformed cycle.
    for _ in 0..runs.len() {
        let next = runs
            .iter()
            .find(|r| r["resumedFrom"].as_str() == Some(cur.as_str()));
        let Some(id) = next.and_then(|r| r["id"].as_str()) else {
            break;
        };
        cur = id.to_owned();
        if is_live(&cur) {
            found = Some(cur.clone());
        }
    }
    found
}

fn items(v: &Value) -> Vec<Value> {
    v["items"]
        .as_array()
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn ids(runs: &[Value]) -> Vec<String> {
    runs.iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect()
}

/// `Err` while the daemon is unreachable; `Ok(None)` when the run ended and nothing took over.
fn find_run(opts: &ClientOptions, old: &str) -> Result<Option<String>, String> {
    let conn = Connection::connect(opts).map_err(|e| e.body.message)?;
    let call = |method: &str, params: Value| {
        conn.call(method, &params, &CallOptions::default())
            .map_err(|e| e.body.message)
    };
    let run = call("run.get", json!({"id": old}))?;
    let task = run["taskId"]
        .as_str()
        .or_else(|| run["run"]["taskId"].as_str());
    let mut scope = json!({"limit": 200});
    if let Some(t) = task {
        scope["taskId"] = json!(t);
    }
    let all = items(&call("run.list", scope.clone())?);
    scope["live"] = json!(true);
    let live = ids(&items(&call("run.list", scope)?));
    Ok(successor(&all, &live, old))
}

/// Forwards a run's events to the pane; when the daemon drops the attach, finds the run again,
/// hands the pane its new source through `swap`, and carries on with the new events.
pub fn forward(
    mut rx: Receiver<TermEvent>,
    events: &async_channel::Sender<TermEvent>,
    swap: &std::sync::mpsc::Sender<Source>,
    plan: Option<Plan>,
    size: (u16, u16),
) {
    let mut plan = plan;
    loop {
        let mut ended = false;
        while let Ok(ev) = rx.recv() {
            ended = matches!(ev, TermEvent::Ended { .. });
            let lost = matches!(&ev, TermEvent::Error(m) if m == LOST);
            if lost && plan.is_some() {
                break;
            }
            if events.send_blocking(without_reason(ev)).is_err() {
                return;
            }
        }
        let Some(p) = plan.as_mut() else {
            return;
        };
        if !ended && !say_lost(events) {
            return;
        }
        match reattach(p, size, events, ended) {
            Some((source, next)) => {
                if swap.send(source).is_err() {
                    return;
                }
                rx = next;
            }
            None => return,
        }
    }
}

/// The terminal's stream says "killed" of every run Captain stops, also of one whose result was just
/// accepted: "Ended · stopped" stood there for two seconds before the run's own state came (Mac
/// mini 12/23). Until then it only ended.
fn without_reason(ev: TermEvent) -> TermEvent {
    match ev {
        TermEvent::Ended { state, .. } if state == "killed" => TermEvent::Ended {
            state: "exited".into(),
            exit_code: None,
        },
        ev => ev,
    }
}

/// Whether the pane is still there to be told.
fn say_lost(events: &async_channel::Sender<TermEvent>) -> bool {
    let msg = tf!(
        "和 Captain 后台断开了，正在重连…",
        "Disconnected from the Captain daemon, reconnecting…"
    );
    events.send_blocking(TermEvent::Error(msg)).is_ok()
}

/// `ended`: the run said that it ended. Most do for good, and the pane shows it; it was told that
/// the daemon was gone instead. Only when the daemon is really away does it say so.
fn reattach(
    p: &mut Plan,
    size: (u16, u16),
    events: &async_channel::Sender<TermEvent>,
    ended: bool,
) -> Option<(Source, Receiver<TermEvent>)> {
    let started = Instant::now();
    let mut told = !ended;
    let mut wait = Duration::from_millis(500);
    while started.elapsed() < GIVE_UP_AFTER {
        thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_secs(5));
        if events.is_closed() {
            return None;
        }
        match find_run(&p.opts, &p.run_id) {
            Ok(Some(id)) => {
                if let Ok(pair) = Source::attach_run(&p.opts, &id, size.0, size.1, p.take_over) {
                    p.run_id = id;
                    return Some(pair);
                }
            }
            Ok(None) if !told => return None,
            Ok(None) => {
                let _ = events.send_blocking(TermEvent::Error(
                    t!(
                        "这次运行已结束，没有接上的新运行",
                        "The run ended; no new run to attach to"
                    )
                    .into(),
                ));
                return None;
            }
            Err(_) if told => {}
            Err(_) => told = say_lost(events),
        }
    }
    let _ = events.send_blocking(TermEvent::Error(tf!(
        "和 Captain 后台断开了，5 分钟内没连上",
        "Disconnected from the Captain daemon; no connection for 5 minutes"
    )));
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The daemon answers later: the pane says so and keeps trying.
    #[test]
    fn a_pane_opened_while_the_daemon_does_not_answer_waits_for_it() {
        let home = tempfile::tempdir().unwrap();
        let mut opts = ClientOptions::from_env(&captain_client::Env::from_process()).unwrap();
        opts.socket_path = home.path().join("none.sock");
        let (source, rx) = Source::attach(&opts, "r_1", 80, 24).unwrap();
        assert_eq!(source.run_id(), Some("r_1"));
        let (tx, said) = async_channel::unbounded();
        let (swap, _swaps) = std::sync::mpsc::channel();
        let waiting = thread::spawn(move || forward(rx, &tx, &swap, source.plan(), (80, 24)));
        let first = said.recv_blocking().unwrap();
        assert!(matches!(first, TermEvent::Error(m) if m.contains("正在重连")));
        thread::sleep(Duration::from_millis(100));
        assert!(!waiting.is_finished());
        // The pane is closed: it stops trying.
        said.close();
        waiting.join().unwrap();
    }

    fn run(id: &str, from: Option<&str>) -> Value {
        json!({"id": id, "resumedFrom": from})
    }

    fn set(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_live_run_stays_and_a_resumed_one_is_followed_to_the_newest_live_run() {
        let runs = [
            run("r1", None),
            run("r2", Some("r1")),
            run("r3", Some("r2")),
            run("other", None),
        ];
        assert_eq!(successor(&runs, &set(&["r1"]), "r1").as_deref(), Some("r1"));
        assert_eq!(successor(&runs, &set(&["r3"]), "r1").as_deref(), Some("r3"));
        assert_eq!(successor(&runs, &set(&["r2"]), "r1").as_deref(), Some("r2"));
        assert_eq!(
            successor(&runs, &set(&["other"]), "r1"),
            None,
            "not in the chain"
        );
        assert_eq!(
            successor(&runs, &set(&[]), "r1"),
            None,
            "ended, nothing resumed"
        );
    }

    #[test]
    fn a_stopped_run_only_ended_as_far_as_its_terminal_knows() {
        let ended = |state: &str, exit_code| TermEvent::Ended {
            state: state.into(),
            exit_code,
        };
        assert_eq!(
            without_reason(ended("killed", Some(0))),
            ended("exited", None)
        );
        assert_eq!(
            without_reason(ended("exited", Some(1))),
            ended("exited", Some(1))
        );
    }

    #[test]
    fn a_cycle_in_resumed_from_ends() {
        let runs = [run("a", Some("b")), run("b", Some("a"))];
        assert_eq!(successor(&runs, &set(&["b"]), "a").as_deref(), Some("b"));
    }
}
