//! Keeps one tree's [`PlanData`] in step with the daemon, like `panel::store` does for the sidebar:
//! any event refetches, never patches. Comment events come as entity `task` (payload `threadId`),
//! so `task` covers PLAN.md, the tree and its threads; `ask` the review; `run` who wrote a comment.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::plandata::{PlanData, PlanDoc, PlanNode, ReviewAsk, RunInfo, Thread};

const DEBOUNCE: Duration = Duration::from_millis(60);
const RECONNECT: Duration = Duration::from_secs(1);

type Shared = Arc<Mutex<Option<Arc<Connection>>>>;

#[derive(Debug)]
pub struct PlanStore {
    pub updates: Receiver<PlanData>,
    conn: Shared,
}

impl PlanStore {
    #[must_use]
    pub fn start(env: Env, root: String) -> Self {
        let (tx, rx) = mpsc::channel();
        let conn: Shared = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&conn);
        let _ = thread::Builder::new()
            .name("plan-store".into())
            .spawn(move || run(&env, &root, &tx, &shared));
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

fn run(env: &Env, root: &str, tx: &Sender<PlanData>, shared: &Shared) {
    let mut data = PlanData {
        root_id: root.to_owned(),
        ..PlanData::default()
    };
    loop {
        match session(env, tx, shared, &mut data) {
            Ok(()) => return,
            Err(e) => {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = None;
                data.error = Some(e.body.message);
                if tx.send(data.clone()).is_err() {
                    return;
                }
            }
        }
        thread::sleep(RECONNECT);
    }
}

fn session(
    env: &Env,
    tx: &Sender<PlanData>,
    shared: &Shared,
    data: &mut PlanData,
) -> Result<(), CaptainError> {
    let conn = Arc::new(Connection::connect(&ClientOptions::from_env(env)?)?);
    let topics: Vec<String> = ["task", "run", "ask"]
        .iter()
        .map(|t| (*t).to_owned())
        .collect();
    let sub = conn.subscribe(&topics, None)?;
    *shared.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&conn));
    refresh(&conn, data)?;
    if tx.send(data.clone()).is_err() {
        return Ok(());
    }
    let mut since: Option<Instant> = None;
    loop {
        let wait = since.map_or(Duration::from_secs(3600), |s| {
            DEBOUNCE.saturating_sub(s.elapsed())
        });
        match sub.events.recv_timeout(wait) {
            Ok(_) => {
                since.get_or_insert_with(Instant::now);
            }
            Err(RecvTimeoutError::Timeout) => {
                if since.take().is_some() {
                    refresh(&conn, data)?;
                    if tx.send(data.clone()).is_err() {
                        return Ok(());
                    }
                }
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

/// Fetch everything the plan views draw for `data.root_id`.
pub fn refresh(conn: &Connection, data: &mut PlanData) -> Result<(), CaptainError> {
    #[derive(serde::Deserialize)]
    struct Tree {
        nodes: Vec<PlanNode>,
    }
    #[derive(serde::Deserialize)]
    struct Threads {
        threads: Vec<Thread>,
    }
    #[derive(serde::Deserialize)]
    struct Asks {
        items: Vec<ReviewAsk>,
    }
    #[derive(serde::Deserialize)]
    struct Runs {
        items: Vec<RunInfo>,
    }
    let root = data.root_id.clone();
    data.nodes = call::<Tree>(conn, "task.tree", &json!({"rootId": root, "depth": 32}))?.nodes;
    // A tree with no plan row yet still has a PLAN.md: plan.get generates it from the tree.
    data.doc = Some(call::<PlanDoc>(conn, "plan.get", &json!({"id": root}))?);
    data.threads = call::<Threads>(conn, "comment.list", &json!({"rootId": root}))?.threads;
    let ids: std::collections::HashSet<&str> = data.nodes.iter().map(|n| n.id.as_str()).collect();
    data.reviews = call::<Asks>(conn, "ask.list", &json!({"state": "open", "limit": 500}))?
        .items
        .into_iter()
        .filter(|a| {
            a.kind == "plan_review" && a.task_id.as_deref().is_some_and(|t| ids.contains(t))
        })
        .collect();
    data.runs = call::<Runs>(conn, "run.list", &json!({"limit": 500}))?
        .items
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
    data.loaded = true;
    data.error = None;
    Ok(())
}
