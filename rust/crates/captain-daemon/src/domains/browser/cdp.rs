//! A Chrome `DevTools` Protocol connection over `--remote-debugging-pipe` (fds 3 and 4, one JSON
//! message per NUL-terminated chunk). A pipe rather than a debugging port: a port on 127.0.0.1
//! would let any process of the user (an agent's shell) drive the browser past every guard here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::sync::{broadcast, mpsc, oneshot};

/// How long one CDP call may take before the caller gets an error.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// A message Chrome sent on its own: `method`, `params`, and the target session it came from.
#[derive(Debug, Clone)]
pub struct CdpEvent {
    pub method: String,
    pub params: Arc<Value>,
    pub session: Option<String>,
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, String>>>;

pub struct Cdp {
    out: mpsc::UnboundedSender<Vec<u8>>,
    pending: Mutex<Pending>,
    next: AtomicU64,
    events: broadcast::Sender<CdpEvent>,
    closed: AtomicBool,
}

impl std::fmt::Debug for Cdp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cdp")
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

fn cdp_error(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, msg)
}

impl Cdp {
    /// Start reading and writing: `to_chrome` is Chrome's fd 3, `from_chrome` its fd 4.
    pub fn start(to_chrome: pipe::Sender, from_chrome: pipe::Receiver) -> Arc<Self> {
        let (out, rx) = mpsc::unbounded_channel();
        // Screencast frames are large and frequent; a slow listener lags rather than blocks.
        let (events, _) = broadcast::channel(4096);
        let me = Arc::new(Self {
            out,
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            events,
            closed: AtomicBool::new(false),
        });
        tokio::spawn(write_loop(to_chrome, rx));
        tokio::spawn(read_loop(Arc::downgrade(&me), from_chrome));
        me
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CdpEvent> {
        self.events.subscribe()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn frame(id: u64, method: &str, params: Value, session: Option<&str>) -> Vec<u8> {
        let mut m = Map::new();
        m.insert("id".into(), json!(id));
        m.insert("method".into(), json!(method));
        m.insert("params".into(), params);
        if let Some(s) = session {
            m.insert("sessionId".into(), json!(s));
        }
        let mut bytes = Value::Object(m).to_string().into_bytes();
        bytes.push(0);
        bytes
    }

    /// Send and wait for Chrome's answer.
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value, CaptainError> {
        if self.is_closed() {
            return Err(cdp_error("the browser has exited"));
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        if self
            .out
            .send(Self::frame(id, method, params, session))
            .is_err()
        {
            self.forget(id);
            return Err(cdp_error("the browser has exited"));
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            // Its page or another agent closed the tab in the middle of this command.
            Ok(Ok(Err(msg))) if msg.contains("with given id") && msg.contains("found") => Err(
                CaptainError::new(ErrorCode::NotFound, "the tab was closed meanwhile")
                    .with_hint("capi browser list shows the open tabs"),
            ),
            Ok(Ok(Err(msg))) => Err(cdp_error(format!("{method}: {msg}"))),
            Ok(Err(_)) => Err(cdp_error("the browser has exited")),
            Err(_) => {
                self.forget(id);
                Err(
                    cdp_error(format!("{method}: no answer from the browser")).with_hint(
                        "the page may be stuck in a script: close the tab and open it again",
                    ),
                )
            }
        }
    }

    /// Send without waiting (request interception must not hold the event loop).
    pub fn send(&self, method: &str, params: Value, session: Option<&str>) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let _ = self.out.send(Self::frame(id, method, params, session));
    }

    fn forget(&self, id: u64) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
    }

    fn dispatch(&self, msg: &[u8]) {
        let Ok(Value::Object(mut m)) = serde_json::from_slice::<Value>(msg) else {
            tracing::warn!("browser sent a message that is not JSON");
            return;
        };
        let session = m
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(id) = m.get("id").and_then(Value::as_u64) {
            let Some(tx) = self
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id)
            else {
                return;
            };
            let answer = match m.remove("error") {
                Some(e) => Err(e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("error")
                    .to_owned()),
                None => Ok(m.remove("result").unwrap_or(Value::Null)),
            };
            let _ = tx.send(answer);
            return;
        }
        if let Some(Value::String(method)) = m.remove("method") {
            let params = m.remove("params").unwrap_or(Value::Null);
            let _ = self.events.send(CdpEvent {
                method,
                params: Arc::new(params),
                session,
            });
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let pending =
            std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner));
        for (_, tx) in pending {
            let _ = tx.send(Err("the browser has exited".to_owned()));
        }
        let _ = self.events.send(CdpEvent {
            method: "Captain.closed".into(),
            params: Arc::new(Value::Null),
            session: None,
        });
    }
}

async fn write_loop(mut w: pipe::Sender, mut rx: mpsc::UnboundedReceiver<Vec<u8>>) {
    while let Some(bytes) = rx.recv().await {
        if w.write_all(&bytes).await.is_err() {
            break;
        }
    }
}

async fn read_loop(me: std::sync::Weak<Cdp>, mut r: pipe::Receiver) {
    let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match r.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let Some(cdp) = me.upgrade() else { return };
        let mut start = buf.len();
        buf.extend_from_slice(&chunk[..n]);
        // Look for NULs only in what just arrived.
        while let Some(pos) = buf[start..].iter().position(|b| *b == 0) {
            let end = start + pos;
            cdp.dispatch(&buf[..end]);
            buf.drain(..=end);
            start = 0;
        }
    }
    if let Some(cdp) = me.upgrade() {
        cdp.close();
    }
}
