//! Keeps a [`Data`] in step with the daemon for a panel. Simple on purpose, as in the TS TUI: any
//! event of a kind refetches that kind's list, never patches it by hand, so a panel can't drift
//! from what the daemon derives (badges, display state). Reconnects by itself.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::model::{Ask, AskTree, Captain, Data, Dep, Node, Run};

/// Events come in bursts (a run's hooks, a tree materializing): one refetch per burst.
const DEBOUNCE: Duration = Duration::from_millis(60);
const RECONNECT: Duration = Duration::from_secs(1);
const TOPICS: [&str; 4] = ["task", "run", "ask", "captain"];

/// The live connection, shared with the panel so actions go out on it.
pub type Shared = Arc<Mutex<Option<Arc<Connection>>>>;

#[derive(Debug)]
pub struct Store {
    pub updates: Receiver<Data>,
    conn: Shared,
}

// Four independent "refetch this" flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Copy)]
struct Dirty {
    tree: bool,
    runs: bool,
    asks: bool,
    captain: bool,
    /// An event only counted in `bumps`: send, nothing to fetch.
    other: bool,
}

impl Dirty {
    const ALL: Self = Self {
        tree: true,
        runs: true,
        asks: true,
        captain: true,
        other: false,
    };

    const fn any(self) -> bool {
        self.tree || self.runs || self.asks || self.captain || self.other
    }
}

impl Store {
    #[must_use]
    pub fn start(env: Env) -> Self {
        let (tx, rx) = mpsc::channel();
        let conn: Shared = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&conn);
        let topics: Vec<String> = TOPICS.iter().map(|t| (*t).to_owned()).collect();
        let _ = thread::Builder::new()
            .name("store".into())
            .spawn(move || run(&env, &topics, &tx, &shared));
        Self { updates: rx, conn }
    }

    /// Send a call; its answer arrives on the returned receiver.
    pub fn call(
        &self,
        method: &str,
        params: &Value,
        opts: &CallOptions,
    ) -> Result<Receiver<Result<Value, CaptainError>>, CaptainError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| {
                CaptainError::new(ErrorCode::DaemonUnavailable, "not connected to captaind")
            })?;
        conn.start_call(method, params, opts)
    }
}

fn run(env: &Env, topics: &[String], tx: &Sender<Data>, shared: &Shared) {
    let mut data = Data::default();
    loop {
        match session(env, topics, tx, shared, &mut data) {
            Ok(()) => return, // the panel went away
            Err(e) => {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = None;
                data.connected = false;
                data.error = Some(e.body.message);
                if tx.send(data.clone()).is_err() {
                    return;
                }
            }
        }
        thread::sleep(RECONNECT);
    }
}

/// One connection's life. `Ok` only when nobody listens any more.
fn session(
    env: &Env,
    topics: &[String],
    tx: &Sender<Data>,
    shared: &Shared,
    data: &mut Data,
) -> Result<(), CaptainError> {
    let conn = Arc::new(Connection::connect(&ClientOptions::from_env(env)?)?);
    let sub = conn.subscribe(topics, None)?;
    *shared.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&conn));
    refresh(&conn, data, Dirty::ALL)?;
    data.connected = true;
    data.loaded = true;
    data.error = None;
    if tx.send(data.clone()).is_err() {
        return Ok(());
    }
    let mut dirty = Dirty::default();
    let mut since: Option<Instant> = None;
    loop {
        let wait = since.map_or(Duration::from_secs(3600), |s| {
            DEBOUNCE.saturating_sub(s.elapsed())
        });
        match sub.events.recv_timeout(wait) {
            Ok(ev) => {
                let entity = ev.get("entity").and_then(Value::as_str).unwrap_or("");
                // Views that fetch their own data (plan docs, comments, diffs) refetch on this.
                *data.bumps.entry(entity.to_owned()).or_default() += 1;
                // By type too: comments, plans and verdicts all arrive as `task` events.
                if let Some(t) = ev.get("type").and_then(Value::as_str) {
                    *data.bumps.entry(t.to_owned()).or_default() += 1;
                }
                dirty.other = true;
                match ev.get("entity").and_then(Value::as_str) {
                    Some("task") => dirty.tree = true,
                    // A run's state shows in its node's display state and icon.
                    // Captain's own run moves its status line too.
                    Some("run") => {
                        dirty.runs = true;
                        dirty.tree = true;
                        dirty.captain = true;
                    }
                    Some("captain") => dirty.captain = true,
                    Some("ask") => {
                        dirty.asks = true;
                        dirty.tree = true;
                    }
                    _ => {}
                }
                since.get_or_insert_with(Instant::now);
            }
            Err(RecvTimeoutError::Timeout) => {
                if dirty.any() {
                    refresh(&conn, data, dirty)?;
                    if tx.send(data.clone()).is_err() {
                        return Ok(());
                    }
                }
                dirty = Dirty::default();
                since = None;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(conn.closed().unwrap_or_else(|| {
                    CaptainError::new(ErrorCode::DaemonUnavailable, "lost captaind")
                }));
            }
        }
    }
}

fn call<T: DeserializeOwned>(
    conn: &Connection,
    method: &str,
    params: &Value,
) -> Result<T, CaptainError> {
    let v = conn.call(method, params, &CallOptions::default())?;
    // External data: checked against the snapshot before it is trusted.
    Api::get()?.check_result(method, &v)?;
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
    struct Runs {
        items: Vec<Run>,
    }
    #[derive(serde::Deserialize)]
    struct Asks {
        trees: Vec<AskTree>,
        loose: Vec<Ask>,
    }
    if dirty.tree {
        let tree = call::<Tree>(conn, "task.tree", &json!({"depth": 32}))?;
        data.nodes = tree.nodes;
        data.deps = tree.deps;
    }
    if dirty.runs {
        let runs: Runs = call(conn, "run.list", &json!({"limit": 500}))?;
        data.runs = runs.items.into_iter().map(|r| (r.id.clone(), r)).collect();
    }
    if dirty.captain {
        let spent = data.captain.as_ref().and_then(|c| c.trial_spent_usd);
        let mut captain: Captain = call(conn, "captain.status", &json!({}))?;
        captain.trial_spent_usd = spent;
        data.captain = Some(captain);
    }
    // Trial spend moves with task events (trial.* are task events). A daemon without trials
    // just leaves it out.
    if (dirty.captain || dirty.tree)
        && let Some(c) = data.captain.as_mut()
    {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Spend {
            spent_today_usd: Option<f64>,
        }
        if let Ok(s) = call::<Spend>(conn, "trial.presets", &json!({})) {
            c.trial_spent_usd = s.spent_today_usd;
        }
    }
    if dirty.asks {
        let asks: Asks = call(conn, "ask.trees", &json!({"routeTo": "user"}))?;
        data.ask_trees = asks.trees;
        data.loose_asks = asks.loose;
    }
    Ok(())
}
