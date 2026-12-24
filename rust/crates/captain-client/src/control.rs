//! The control connection (TECH_DESIGN §9.1): `hello` → `welcome`, then `req`/`res` and `sub`/`evt`
//! frames. One reader thread routes responses to their callers and events to their subscriptions.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{Api, CaptainError, ErrorBody, ErrorCode, PROTOCOL_VERSION};
use serde_json::{Map, Value, json};

use crate::UNAVAILABLE_HINT;
use crate::env::{Credential, Env};

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub socket_path: PathBuf,
    pub build_hash: String,
    pub client_version: String,
    /// `cli`, `hook` or `desktop` (the snapshot's `hello.client.kind`).
    pub client_kind: &'static str,
    pub credential: Option<Credential>,
    /// The daemon answers hello in microseconds, unless its disk is slow or the machine is busy.
    pub connect_timeout: Duration,
}

/// How long `capi` waits for a daemon that is there. An agent whose command fails with
/// `daemon_unavailable` reports it and stops, so a slow disk ended its work after 2 s. A daemon
/// that is gone refuses at once.
const PATIENCE: Duration = Duration::from_secs(30);

impl ClientOptions {
    /// For a command somebody waits for, rather than a window that has to say what is going on.
    #[must_use]
    pub fn patient(self) -> Self {
        Self {
            connect_timeout: PATIENCE,
            ..self
        }
    }

    /// Options for a `capi` process: socket, build and identity from the environment.
    pub fn from_env(env: &Env) -> Result<Self, CaptainError> {
        Ok(Self {
            socket_path: env.socket_path(),
            build_hash: env.build_hash(),
            client_version: env.build_hash(),
            client_kind: "cli",
            credential: env.credential()?,
            connect_timeout: Duration::from_secs(2),
        })
    }

    pub(crate) fn hello(&self, mode: &str) -> Value {
        let mut hello = json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "buildHash": self.build_hash,
            "client": {"kind": self.client_kind, "version": self.client_version},
            "mode": mode,
        });
        if let (Some(c), Some(obj)) = (&self.credential, hello.as_object_mut()) {
            obj.insert("credential".into(), c.to_json());
        }
        hello
    }
}

/// It holds its socket, so starting another one is no help.
const BUSY_HINT: &str = "it is busy or stuck, and nothing was sent: try again in a minute; if it stays like this, `capi doctor` says more";

/// `req.opts` (§10.3).
#[derive(Debug, Clone, Default)]
pub struct CallOptions {
    pub dry_run: bool,
    pub idempotency_key: Option<String>,
    pub confirmed: bool,
}

impl CallOptions {
    fn to_json(&self) -> Option<Value> {
        let mut o = Map::new();
        if self.dry_run {
            o.insert("dryRun".into(), Value::Bool(true));
        }
        if let Some(k) = &self.idempotency_key {
            o.insert("idempotencyKey".into(), Value::String(k.clone()));
        }
        if self.confirmed {
            o.insert("confirmed".into(), Value::Bool(true));
        }
        (!o.is_empty()).then_some(Value::Object(o))
    }
}

type Reply = Result<Value, CaptainError>;

struct Sub {
    topics: Vec<String>,
    tx: Sender<Value>,
    last_seq: Option<u64>,
}

struct Shared {
    writer: Mutex<UnixStream>,
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    subs: Mutex<HashMap<u64, Sub>>,
    closed: Mutex<Option<CaptainError>>,
    next_id: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A panic elsewhere must not take the connection down with a second one.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn send(&self, frame: &Value) -> Result<(), CaptainError> {
        let bytes = encode_frame(frame)?;
        lock(&self.writer)
            .write_all(&bytes)
            .map_err(|_| unavailable("lost the connection to captaind"))
    }

    fn fail(&self, e: &CaptainError) {
        lock(&self.closed).get_or_insert_with(|| e.clone());
        for (_, tx) in lock(&self.pending).drain() {
            let _ = tx.send(Err(e.clone()));
        }
        // Dropping the senders ends every subscription's iterator.
        lock(&self.subs).clear();
    }
}

fn unavailable(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::DaemonUnavailable, message).with_hint(UNAVAILABLE_HINT)
}

/// The request was sent and the daemon went away: it may have been carried out.
fn no_answer() -> CaptainError {
    unavailable("captaind closed the connection").with_hint(format!(
        "captaind stopped before it answered, so this may have gone through: check before you repeat it (the same message to an agent can be sent again, it arrives once). If it stays down, {UNAVAILABLE_HINT}"
    ))
}

/// Written by a daemon that could not start (captain-daemon `StartFailure`), beside its socket, and
/// removed by one that did: the reason on the first line, what to do about it below. launchd keeps
/// restarting such a daemon, so "start it" alone would send the person in circles.
#[must_use]
pub fn start_failure(home: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(home.join("captaind.start-error")).ok()?;
    let (reason, hint) = text.split_once('\n').unwrap_or((&text, ""));
    (!reason.is_empty()).then(|| (reason.to_owned(), hint.trim().to_owned()))
}

/// A live control connection. Cheap to share across threads by reference.
#[derive(Debug)]
pub struct Connection {
    actor: String,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shared")
    }
}

/// Events of one subscription, in order. Ends when the connection drops or on `unsubscribe`.
#[derive(Debug)]
pub struct Subscription {
    pub id: u64,
    pub events: Receiver<Value>,
}

pub(crate) fn open_socket(opts: &ClientOptions) -> Result<UnixStream, CaptainError> {
    let path = &opts.socket_path;
    let stream = UnixStream::connect(path).map_err(|e| {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => "ENOENT".to_owned(),
            std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED".to_owned(),
            std::io::ErrorKind::PermissionDenied => "EACCES".to_owned(),
            k => format!("{k}"),
        };
        let message = format!("captaind is not running ({code} at {})", path.display());
        match path.parent().and_then(start_failure) {
            Some((reason, hint)) => {
                let e = CaptainError::new(
                    ErrorCode::DaemonUnavailable,
                    format!("{message}: it could not start: {reason}"),
                );
                if hint.is_empty() {
                    e
                } else {
                    e.with_hint(hint)
                }
            }
            None => unavailable(message),
        }
    })?;
    stream
        .set_read_timeout(Some(opts.connect_timeout))
        .map_err(|_| unavailable("cannot configure the socket"))?;
    Ok(stream)
}

/// A signal that arrives while it waits (a child ended, Ctrl-Z and back) is no lost connection.
pub(crate) fn read_some(from: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match from.read(buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            read => return read,
        }
    }
}

/// Read frames until `welcome`. Returns the actor and whatever bytes came after it.
pub(crate) fn handshake(
    stream: &mut UnixStream,
    decoder: &mut FrameDecoder,
) -> Result<String, CaptainError> {
    let mut buf = [0u8; 8192];
    loop {
        if let Some(frame) = decoder.next_message()? {
            check_server_frame(&frame)?;
            return match frame.get("t").and_then(Value::as_str) {
                Some("welcome") => Ok(frame
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or("external")
                    .to_owned()),
                Some("reject") => Err(error_of(frame.get("error"))),
                _ => Err(CaptainError::new(
                    ErrorCode::Internal,
                    "daemon answered hello with something other than welcome",
                )),
            };
        }
        let n = read_some(stream, &mut buf).map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                let waited = stream.read_timeout().ok().flatten().unwrap_or_default();
                unavailable(format!(
                    "captaind is there but did not answer in {} s",
                    waited.as_secs().max(1)
                ))
                .with_hint(BUSY_HINT)
            }
            _ => unavailable("lost the connection to captaind"),
        })?;
        if n == 0 {
            return Err(unavailable("captaind closed the connection"));
        }
        decoder.feed(&buf[..n]);
    }
}

fn check_server_frame(frame: &Value) -> Result<(), CaptainError> {
    Api::get()?.check_server_frame(frame).map_err(|_| {
        CaptainError::new(
            ErrorCode::Internal,
            "daemon sent a frame this capi CLI does not understand",
        )
    })
}

pub(crate) fn error_of(v: Option<&Value>) -> CaptainError {
    v.and_then(|e| serde_json::from_value::<ErrorBody>(e.clone()).ok())
        .map_or_else(
            || CaptainError::new(ErrorCode::Internal, "daemon sent an unreadable error"),
            CaptainError::from,
        )
}

impl Connection {
    pub fn connect(opts: &ClientOptions) -> Result<Self, CaptainError> {
        let mut stream = open_socket(opts)?;
        let mut decoder = FrameDecoder::default();
        let hello = encode_frame(&opts.hello("control"))?;
        stream
            .write_all(&hello)
            .map_err(|_| unavailable("lost the connection to captaind"))?;
        let actor = handshake(&mut stream, &mut decoder)?;
        stream
            .set_read_timeout(None)
            .map_err(|_| unavailable("cannot configure the socket"))?;
        let reader = stream
            .try_clone()
            .map_err(|_| unavailable("cannot clone the socket"))?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(stream),
            pending: Mutex::new(HashMap::new()),
            subs: Mutex::new(HashMap::new()),
            closed: Mutex::new(None),
            next_id: AtomicU64::new(1),
        });
        let s = Arc::clone(&shared);
        thread::Builder::new()
            .name("captaind-reader".into())
            .spawn(move || read_loop(reader, decoder, &s))
            .map_err(|_| CaptainError::new(ErrorCode::Internal, "cannot start reader thread"))?;
        Ok(Self { actor, shared })
    }

    /// `user`, `captain`, `leader`, … as the daemon sees this caller.
    #[must_use]
    pub fn actor(&self) -> &str {
        &self.actor
    }

    /// Call a method and block for its result.
    pub fn call(&self, method: &str, params: &Value, opts: &CallOptions) -> Reply {
        let rx = self.start_call(method, params, opts)?;
        rx.recv().unwrap_or_else(|_| Err(no_answer()))
    }

    /// Send a request and return where its answer will arrive, so a UI can keep drawing meanwhile.
    pub fn start_call(
        &self,
        method: &str,
        params: &Value,
        opts: &CallOptions,
    ) -> Result<Receiver<Reply>, CaptainError> {
        if let Some(e) = lock(&self.shared.closed).clone() {
            return Err(e);
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let mut req = json!({"t": "req", "id": id, "method": method, "params": params});
        if let (Some(o), Some(obj)) = (opts.to_json(), req.as_object_mut()) {
            obj.insert("opts".into(), o);
        }
        if let Err(e) = self.shared.send(&req) {
            lock(&self.shared.pending).remove(&id);
            return Err(e);
        }
        Ok(rx)
    }

    /// Stream events for `topics` (§9.2). On `lagged` the reader resubscribes from the last seq it
    /// saw, so a slow reader misses nothing.
    pub fn subscribe(
        &self,
        topics: &[String],
        since_seq: Option<u64>,
    ) -> Result<Subscription, CaptainError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.subs).insert(
            id,
            Sub {
                topics: topics.to_vec(),
                tx,
                last_seq: since_seq,
            },
        );
        let mut sub = json!({"t": "sub", "id": id, "topics": topics});
        if let (Some(seq), Some(obj)) = (since_seq, sub.as_object_mut()) {
            obj.insert("sinceSeq".into(), json!(seq));
        }
        self.shared.send(&sub)?;
        Ok(Subscription { id, events: rx })
    }

    pub fn unsubscribe(&self, id: u64) {
        if lock(&self.shared.subs).remove(&id).is_some() {
            let _ = self.shared.send(&json!({"t": "unsub", "id": id}));
        }
    }

    /// Why the connection is gone, once it is.
    #[must_use]
    pub fn closed(&self) -> Option<CaptainError> {
        lock(&self.shared.closed).clone()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = lock(&self.shared.writer).shutdown(std::net::Shutdown::Both);
    }
}

fn read_loop(mut stream: UnixStream, mut decoder: FrameDecoder, shared: &Arc<Shared>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        loop {
            match decoder.next_message() {
                Ok(Some(frame)) => {
                    if let Err(e) = dispatch(&frame, shared) {
                        shared.fail(&e);
                        return;
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    shared.fail(&CaptainError::new(
                        ErrorCode::Internal,
                        "bad frame from daemon",
                    ));
                    return;
                }
            }
        }
        match read_some(&mut stream, &mut buf) {
            Ok(0) | Err(_) => {
                shared.fail(&no_answer());
                return;
            }
            Ok(n) => decoder.feed(&buf[..n]),
        }
    }
}

/// A daemon newer than this client may send events and frames of kinds it does not know: they are
/// passed over (docs/PROTOCOL.md). Ending the connection over one left an app that was open during
/// an update without any news. A call still gets its answer: that it can't be read.
fn unreadable(frame: &Value, e: CaptainError, shared: &Shared) -> Result<(), CaptainError> {
    match frame.get("t").and_then(Value::as_str) {
        Some("res") => {
            let id = frame.get("id").and_then(Value::as_u64);
            if let Some(tx) = id.and_then(|id| lock(&shared.pending).remove(&id)) {
                let _ = tx.send(Err(e));
            }
            Ok(())
        }
        None | Some("reject") => Err(e),
        Some(_) => Ok(()),
    }
}

fn dispatch(frame: &Value, shared: &Shared) -> Result<(), CaptainError> {
    if let Err(e) = check_server_frame(frame) {
        return unreadable(frame, e, shared);
    }
    let id = frame.get("id").and_then(Value::as_u64);
    match frame.get("t").and_then(Value::as_str) {
        Some("res") => {
            let Some(tx) = id.and_then(|id| lock(&shared.pending).remove(&id)) else {
                return Ok(());
            };
            let reply = if frame.get("ok") == Some(&Value::Bool(true)) {
                Ok(frame.get("result").cloned().unwrap_or(Value::Null))
            } else {
                Err(error_of(frame.get("error")))
            };
            let _ = tx.send(reply);
        }
        Some("reject") => return Err(error_of(frame.get("error"))),
        Some("evt") => {
            let sub_id = frame.get("sub").and_then(Value::as_u64);
            let Some(event) = frame.get("event") else {
                return Ok(());
            };
            let seq = event.get("seq").and_then(Value::as_u64);
            let mut subs = lock(&shared.subs);
            let Some(sub) = sub_id.and_then(|s| subs.get_mut(&s)) else {
                return Ok(());
            };
            // Replay and live can overlap by a few events around the switch; seq makes it exact.
            if let (Some(seq), Some(last)) = (seq, sub.last_seq)
                && seq <= last
            {
                return Ok(());
            }
            if seq.is_some() {
                sub.last_seq = seq;
            }
            let _ = sub.tx.send(event.clone());
        }
        Some("lagged") => {
            let sub_id = frame.get("sub").and_then(Value::as_u64);
            let last = frame.get("lastSeq").and_then(Value::as_u64).unwrap_or(0);
            let resub = {
                let mut subs = lock(&shared.subs);
                sub_id.and_then(|s| subs.get_mut(&s)).map(|sub| {
                    let seq = sub.last_seq.unwrap_or(0).max(last);
                    sub.last_seq = Some(seq);
                    (sub.topics.clone(), seq)
                })
            };
            if let (Some(id), Some((topics, seq))) = (sub_id, resub) {
                shared.send(&json!({"t": "unsub", "id": id}))?;
                shared.send(&json!({"t": "sub", "id": id, "topics": topics, "sinceSeq": seq}))?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn a_signal_while_it_waits_is_not_a_lost_connection() {
        struct Signalled(u8);
        impl Read for Signalled {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 > 0 {
                    self.0 -= 1;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                buf[0] = b'x';
                Ok(1)
            }
        }
        assert_eq!(read_some(&mut Signalled(2), &mut [0; 8]).unwrap(), 1);
    }

    #[test]
    fn a_daemon_that_is_busy_is_not_called_gone() {
        let dir = std::env::temp_dir().join(format!("capi-busy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket_path = dir.join("s");
        let _listens = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let opts = ClientOptions {
            socket_path,
            build_hash: String::new(),
            client_version: String::new(),
            client_kind: "cli",
            credential: None,
            connect_timeout: Duration::from_millis(50),
        };
        let e = Connection::connect(&opts).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(e.body.code, ErrorCode::DaemonUnavailable);
        // The desktop app starts a daemon when it reads "not running".
        assert!(!e.body.message.contains("not running"), "{e}");
        assert_eq!(e.body.hint.as_deref(), Some(BUSY_HINT));
    }

    #[test]
    fn what_a_newer_daemon_adds_does_not_end_the_connection() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let shared = Shared {
            writer: Mutex::new(ours),
            pending: Mutex::default(),
            subs: Mutex::default(),
            closed: Mutex::default(),
            next_id: AtomicU64::new(1),
        };
        let (tx, answer) = channel();
        lock(&shared.pending).insert(7, tx);
        let (tx, events) = channel();
        let topics = Vec::new();
        let sub = Sub {
            topics,
            tx,
            last_seq: None,
        };
        lock(&shared.subs).insert(1, sub);
        let event = |seq: u64, kind: &str| {
            json!({"t": "evt", "sub": 1, "later": true, "event": {
                "seq": seq, "ts": "2026-12-24T05:00:00.000Z", "actor": "system", "type": kind,
                "entity": "task", "entityId": "t_1", "payload": {}, "cmdId": null, "later": 1,
            }})
        };
        for frame in [
            event(1, "task.invented_later"),
            json!({"t": "invented_later"}),
            event(2, "task.updated"),
            json!({"t": "res", "id": 7, "ok": "perhaps"}),
        ] {
            dispatch(&frame, &shared).unwrap();
        }
        let got: Vec<Value> = events.try_iter().collect();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["seq"], 2);
        assert!(answer.try_recv().unwrap().is_err());
    }
}
