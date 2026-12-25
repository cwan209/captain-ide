//! The connection to captaind behind the store: one thread that subscribes to events and refetches
//! what they touch, as the TUI's `panel/store.rs` does. Any event of a kind refetches that kind's
//! list, never patches it by hand, so a page can't drift from what the daemon derives (badges,
//! display state). Pushed, never polled; reconnects by itself with backoff. No GPUI here.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::model::{Ask, AskTree, Captain, Data, Dep, Node, Restart, Run, Spent};
use super::order;
use super::picks;
use super::silence::Silence;
use crate::{t, tf};

/// Events come in bursts (a run's hooks, a tree materializing): one refetch per burst.
const DEBOUNCE: Duration = Duration::from_millis(60);
/// How long new tokens and cost may wait. Every working agent sends them several times a second, and
/// each refetch reads the whole tree: with ten agents and 1,200 tasks the daemon used a full core.
const USAGE_WAIT: Duration = Duration::from_secs(2);
/// Runs per read, the most `run.list` gives at once.
pub const RUNS_PAGE: usize = 500;
/// Characters of each brief and acceptance the list of all tasks carries: enough for the folded
/// text on a task's page, which reads the rest ([`super::Store::load_text`]).
const LIST_TEXT: usize = 1000;
pub(super) const TOPICS: [&str; 6] = ["task", "run", "ask", "captain", "source", "subscription"];

/// The live connection, shared so calls go out on it.
pub type Shared = Arc<Mutex<Option<Arc<Connection>>>>;
pub type Reply = Result<Value, CaptainError>;

#[derive(Debug)]
pub struct Live {
    /// A fresh copy of the whole cache after each change.
    pub updates: async_channel::Receiver<Data>,
    /// Whether the daemon is there but answers nothing.
    pub silent: async_channel::Receiver<bool>,
    silence: Silence,
    conn: Shared,
}

/// Which lists an event makes stale.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Dirty {
    pub tree: bool,
    pub runs: bool,
    pub asks: bool,
    pub captain: bool,
    pub trials: bool,
    /// Counted in `bumps` only.
    pub other: bool,
}

impl Dirty {
    const ALL: Self = Self {
        tree: true,
        runs: true,
        asks: true,
        captain: true,
        trials: true,
        other: false,
    };

    /// Marks what `ev` touches and counts it in `bumps` (by entity and by type: comments, plans
    /// and verdicts all arrive as `task` events) for pages that fetch their own data.
    pub fn note(&mut self, ev: &Value, data: &mut Data) {
        let entity = ev.get("entity").and_then(Value::as_str).unwrap_or("");
        *data.bumps.entry(entity.to_owned()).or_default() += 1;
        if let Some(t) = ev.get("type").and_then(Value::as_str) {
            *data.bumps.entry(t.to_owned()).or_default() += 1;
        }
        let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
        // What an agent says or logs about a task leaves the task as it was.
        if (kind.starts_with("task.") || kind.starts_with("plan."))
            && !matches!(kind, "task.logged" | "task.commits_changed")
            && let Some(id) = ev.get("entityId").and_then(Value::as_str)
        {
            let hands = data.hands.entry(id.to_owned()).or_default();
            if ev.get("actor").and_then(Value::as_str) == Some("user") {
                hands.own += 1;
            } else {
                hands.others += 1;
            }
        }
        if kind == "task.unarchived" {
            let ids = ev.pointer("/payload/ids").and_then(Value::as_array);
            for id in ids.into_iter().flatten().filter_map(Value::as_str) {
                *data.restored.entry(id.to_owned()).or_default() += 1;
            }
        }
        self.other = true;
        match entity {
            // New commits change only the code page, which refetches on its bump.
            "task" if kind == "task.commits_changed" => {}
            "task" => {
                self.tree = true;
                self.trials |= kind.starts_with("trial.");
            }
            // An agent goes on to something else many times an hour; its task stays as it was.
            "run" if kind == "run.activity_changed" => self.runs = true,
            // A run's state shows in its node's display state; Captain's run in its status, and an
            // eval variant's spend in Captain's title.
            "run" => {
                self.runs = true;
                self.tree = true;
                self.captain = true;
            }
            "captain" => self.captain = true,
            "ask" => {
                self.asks = true;
                self.tree = true;
            }
            _ => {}
        }
    }
}

/// When what an event touched is read again.
fn wait_for(ev: &Value) -> Duration {
    if ev.get("type").and_then(Value::as_str) == Some("run.usage") {
        USAGE_WAIT
    } else {
        DEBOUNCE
    }
}

/// Wait before reconnect attempt `n` (0-based): 0.5 s doubling to 8 s.
#[must_use]
pub fn backoff(n: u32) -> Duration {
    Duration::from_millis(500u64.saturating_mul(1u64 << n.min(4)))
}

impl Live {
    #[must_use]
    pub fn start(env: Env) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let conn: Shared = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&conn);
        let _ = thread::Builder::new()
            .name("store".into())
            .spawn(move || run(&env, &tx, &shared));
        let (silence, silent) = Silence::new();
        Self {
            updates: rx,
            silent,
            silence,
            conn,
        }
    }

    /// Sends a call; the answer arrives on the returned receiver.
    pub fn call(
        &self,
        method: &str,
        params: &Value,
        opts: &CallOptions,
    ) -> Result<std::sync::mpsc::Receiver<Reply>, CaptainError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| {
                CaptainError::new(
                    ErrorCode::DaemonUnavailable,
                    t!(
                        "还没连上 Quoll 后台",
                        "Not connected to the Quoll daemon yet"
                    ),
                )
            })?;
        conn.start_call(method, params, opts)
    }

    /// Waits for a call's answer; `None` once the connection is gone.
    pub fn wait(&self, answer: &std::sync::mpsc::Receiver<Reply>) -> Option<Reply> {
        self.silence.wait(answer, || {
            self.call("system.status", &json!({}), &CallOptions::default())
                .ok()
        })
    }
}

fn run(env: &Env, tx: &async_channel::Sender<Data>, shared: &Shared) {
    let mut data = Data::default();
    let mut failures = 0;
    let mut started: Option<Instant> = None;
    // Kept on screen while still offline: the next retry's ENOENT would otherwise hide it.
    let mut start_failed: Option<String> = None;
    loop {
        match session(env, tx, shared, &mut data) {
            Ok(()) => return, // the app went away
            Err(e) => {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = None;
                // A session that got connected starts the backoff over.
                if data.connected {
                    failures = 0;
                    start_failed = None;
                }
                let mut message = start_failed.as_ref().map_or_else(
                    || e.body.message.clone(),
                    |why| tf!("{why}（{}）", "{why} ({})", e.body.message),
                );
                if super::start::should_start(env, &e) && super::start::is_due(env, started) {
                    started = Some(Instant::now());
                    message = match super::start::start_daemon(env) {
                        Ok(()) => {
                            t!("正在启动 Quoll 后台…", "Starting the Quoll daemon…").to_owned()
                        }
                        Err(why) => {
                            start_failed = Some(why.clone());
                            why
                        }
                    };
                }
                let changed = data.connected || data.error.as_deref() != Some(&message);
                data.connected = false;
                data.error = Some(message);
                if changed && tx.send_blocking(data.clone()).is_err() {
                    return;
                }
            }
        }
        thread::sleep(backoff(failures));
        failures = failures.saturating_add(1);
    }
}

/// One connection's life. `Ok` only when nobody listens any more.
fn session(
    env: &Env,
    tx: &async_channel::Sender<Data>,
    shared: &Shared,
    data: &mut Data,
) -> Result<(), CaptainError> {
    // The daemon notifies the person itself while no app is there.
    let opts = ClientOptions {
        client_kind: "desktop",
        ..ClientOptions::from_env(env)?
    };
    let conn = Arc::new(Connection::connect(&opts)?);
    let topics: Vec<String> = TOPICS.iter().map(|t| (*t).to_owned()).collect();
    let sub = conn.subscribe(&topics, None)?;
    *shared.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&conn));
    refresh(&conn, data, Dirty::ALL)?;
    let status = conn
        .call("system.status", &json!({}), &CallOptions::default())
        .ok();
    let said = |key: &str| status.as_ref()?.get(key)?.as_str().map(str::to_owned);
    data.daemon_build = said("buildHash");
    data.restart = if said("phase").as_deref() == Some("safe_mode") {
        Some(Restart::Crashed)
    } else {
        super::start::rebuilt_since(
            env,
            data.daemon_build.as_deref(),
            said("startedAt").as_deref(),
        )
        .then_some(Restart::OldBuild)
    };
    data.connects += 1;
    data.connected = true;
    data.loaded = true;
    data.error = None;
    if tx.send_blocking(data.clone()).is_err() {
        return Ok(());
    }
    let mut dirty = Dirty::default();
    let mut due: Option<Instant> = None;
    loop {
        let wait = due.map_or(Duration::from_secs(3600), |d| {
            d.saturating_duration_since(Instant::now())
        });
        match sub.events.recv_timeout(wait) {
            Ok(ev) => {
                dirty.note(&ev, data);
                let at = Instant::now() + wait_for(&ev);
                due = Some(due.map_or(at, |d| d.min(at)));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if dirty != Dirty::default() {
                    refresh(&conn, data, dirty)?;
                    if tx.send_blocking(data.clone()).is_err() {
                        return Ok(());
                    }
                }
                dirty = Dirty::default();
                due = None;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(conn.closed().unwrap_or_else(|| {
                    CaptainError::new(
                        ErrorCode::DaemonUnavailable,
                        t!(
                            "和 Quoll 后台的连接断了",
                            "Lost the connection to the Quoll daemon"
                        ),
                    )
                }));
            }
        }
    }
}

/// Everything as it is now, read once by a program that is not the open app.
pub fn once(env: &Env) -> Result<Data, CaptainError> {
    let conn = Connection::connect(&ClientOptions::from_env(env)?)?;
    let mut data = Data::default();
    refresh(&conn, &mut data, Dirty::ALL)?;
    data.loaded = true;
    Ok(data)
}

fn call<T: DeserializeOwned>(
    conn: &Connection,
    method: &str,
    params: &Value,
) -> Result<T, CaptainError> {
    let v = conn.call(method, params, &CallOptions::default())?;
    // External data: checked against the snapshot before it is trusted.
    Api::get()?.check_answer(method, &v)?;
    serde_json::from_value(v)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{method}: {e}")))
}

fn refresh(conn: &Connection, data: &mut Data, dirty: Dirty) -> Result<(), CaptainError> {
    #[derive(serde::Deserialize)]
    struct Tree {
        nodes: Vec<Node>,
        #[serde(default)]
        deps: Vec<Dep>,
    }
    #[derive(serde::Deserialize)]
    struct Cost {
        captain: Option<Spent>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Presets {
        spent_today_usd: Option<f64>,
    }
    #[derive(serde::Deserialize)]
    struct Trials {
        items: Vec<picks::Row>,
    }
    #[derive(serde::Deserialize)]
    struct Shown {
        baseline: Option<Value>,
    }
    #[derive(serde::Deserialize)]
    struct Runs {
        items: Vec<Run>,
    }
    #[derive(serde::Deserialize)]
    struct Asks {
        trees: Vec<AskTree>,
        loose: Vec<Ask>,
    }
    if dirty.tree {
        let tree: Tree = call(
            conn,
            "task.tree",
            &json!({"depth": 32, "maxText": LIST_TEXT}),
        )?;
        data.nodes = tree.nodes;
        data.deps = tree.deps;
        let deps = data.deps.iter();
        let deps: Vec<_> = deps
            .map(|x| (x.blocker_id.as_str(), x.blocked_id.as_str()))
            .collect();
        order::subtasks(&mut data.nodes, &deps);
    }
    if dirty.runs {
        let runs: Runs = call(conn, "run.list", &json!({"limit": RUNS_PAGE}))?;
        let mut items = runs.items;
        if items.len() == RUNS_PAGE {
            // A leader starts first and works longest: 500 newer runs must not hide it.
            let live = json!({"limit": RUNS_PAGE, "live": true});
            items.extend(call::<Runs>(conn, "run.list", &live)?.items);
        }
        data.runs = items.into_iter().map(|r| (r.id.clone(), r)).collect();
    }
    if dirty.captain {
        let mut c = call::<Captain>(conn, "captain.status", &json!({}))?;
        c.spent = call::<Cost>(conn, "run.cost", &json!({}))?.captain;
        // A daemon without trials, or a config it cannot read, just leaves the title without it.
        c.trial_spent_usd = call::<Presets>(conn, "trial.presets", &json!({}))
            .ok()
            .and_then(|t| t.spent_today_usd);
        data.captain = Some(c);
    }
    if dirty.asks {
        let asks: Asks = call(conn, "ask.trees", &json!({"routeTo": "user"}))?;
        data.ask_trees = asks.trees;
        data.loose_asks = asks.loose;
    }
    if dirty.trials {
        // A daemon without trials has none that wait.
        let rows = call::<Trials>(conn, "trial.list", &json!({}));
        let over = picks::over(rows.map(|t| t.items).unwrap_or_default());
        // One on a task with work of its own only compares: the daemon refuses every pick.
        let compares = |row: &picks::Row| {
            call::<Shown>(conn, "trial.show", &json!({"trialId": row.id}))
                .is_ok_and(|t| t.baseline.is_some())
        };
        let waits = over.into_iter().filter(|row| !compares(row));
        data.picks = waits.map(picks::ask).collect();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Hands;

    /// The daemon drops a client whose topics it does not know, and the app then never connects.
    #[test]
    fn the_daemon_knows_every_topic() {
        let sub = json!({"t": "sub", "id": 1, "topics": TOPICS});
        Api::get().unwrap().check_client_frame(&sub).unwrap();
    }

    #[test]
    fn events_mark_what_to_refetch_and_count_bumps() {
        let mut data = Data::default();
        let mut d = Dirty::default();
        d.note(&json!({"entity": "ask", "type": "ask.created"}), &mut data);
        assert!(d.asks && d.tree && !d.runs);
        d.note(
            &json!({"entity": "task", "type": "comment.added"}),
            &mut data,
        );
        assert_eq!(data.bumps.get("task"), Some(&1));
        assert_eq!(data.bumps.get("comment.added"), Some(&1));
        let mut d = Dirty::default();
        d.note(
            &json!({"entity": "task", "type": "task.commits_changed", "id": "t1"}),
            &mut data,
        );
        assert!(!d.tree && d.other);
        assert_eq!(data.bumps.get("task.commits_changed"), Some(&1));
        for actor in ["user", "captain", "run:r_1"] {
            let ev =
                json!({"entity": "task", "type": "task.updated", "entityId": "t1", "actor": actor});
            Dirty::default().note(&ev, &mut data);
        }
        let said = json!({"entity": "task", "type": "comment.added", "entityId": "t1", "actor": "run:r_1"});
        Dirty::default().note(&said, &mut data);
        assert_eq!(data.hands["t1"], Hands { own: 1, others: 2 });
        let back = json!({"entity": "task", "type": "task.unarchived", "entityId": "t1",
            "payload": {"ids": ["t1", "t2"]}});
        Dirty::default().note(&back, &mut data);
        assert_eq!((data.restored["t1"], data.restored["t2"]), (1, 1));
        let mut d = Dirty::default();
        d.note(&json!({"entity": "task", "type": "trial.done"}), &mut data);
        assert!(d.tree && d.trials);
        let mut d = Dirty::default();
        let ev = json!({"entity": "run", "type": "run.activity_changed", "entityId": "r1"});
        d.note(&ev, &mut data);
        assert!(d.runs && !d.tree && !d.captain);
        let mut w = Dirty::default();
        w.note(&json!({"entity": "wiki"}), &mut data);
        assert_eq!(
            w,
            Dirty {
                other: true,
                ..Dirty::default()
            }
        );
        assert_eq!(wait_for(&json!({"type": "run.usage"})), USAGE_WAIT);
        assert_eq!(wait_for(&json!({"type": "run.ended"})), DEBOUNCE);
        assert_eq!(backoff(0), Duration::from_millis(500));
        assert_eq!(backoff(9), Duration::from_secs(8));
    }
}
