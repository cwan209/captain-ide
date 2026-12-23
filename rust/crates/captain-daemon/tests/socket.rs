// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The runtime over a real Unix socket: hello/welcome, the dispatcher's pipeline, subscriptions
//! with replay, the single-instance lock, and a domain plugged in from outside the crate.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use captain_daemon::events::{EventLog, MemoryEventLog};
use captain_daemon::{Call, Daemon, DaemonConfig, Domain, Outcome, Registry, Runtime};
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, ErrorCode, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::task::JoinHandle;

struct Client {
    sock: UnixStream,
    dec: FrameDecoder,
    next_id: u64,
    /// Frames that arrived while waiting for a response.
    stash: std::collections::VecDeque<Value>,
}

impl Client {
    async fn connect(path: &Path) -> Self {
        Self {
            sock: UnixStream::connect(path).await.unwrap(),
            dec: FrameDecoder::default(),
            next_id: 1,
            stash: std::collections::VecDeque::new(),
        }
    }

    async fn send(&mut self, frame: &Value) {
        self.sock
            .write_all(&encode_frame(frame).unwrap())
            .await
            .unwrap();
    }

    /// The next frame, or `None` when the daemon closed the connection.
    async fn recv(&mut self) -> Option<Value> {
        if let Some(f) = self.stash.pop_front() {
            return Some(f);
        }
        self.recv_wire().await
    }

    async fn recv_wire(&mut self) -> Option<Value> {
        let mut buf = [0u8; 8192];
        loop {
            if let Some(m) = self.dec.next_message().unwrap() {
                return Some(m);
            }
            let n = tokio::time::timeout(Duration::from_secs(5), self.sock.read(&mut buf))
                .await
                .expect("no frame within 5 s")
                .unwrap();
            if n == 0 {
                return None;
            }
            self.dec.feed(&buf[..n]);
        }
    }

    async fn hello(&mut self, credential: Option<Value>) -> Value {
        let mut hello = json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "buildHash": "test",
            "client": { "kind": "cli", "version": "0" },
            "mode": "control",
        });
        if let Some(c) = credential {
            hello["credential"] = c;
        }
        self.send(&hello).await;
        self.recv().await.unwrap()
    }

    async fn user(path: &Path, home: &Path) -> Self {
        let key = std::fs::read_to_string(home.join("user.key")).unwrap();
        let mut c = Self::connect(path).await;
        let w = c
            .hello(Some(json!({ "kind": "user", "key": key.trim() })))
            .await;
        assert_eq!(w["t"], "welcome", "{w}");
        c
    }

    async fn call_opts(&mut self, method: &str, params: Value, opts: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(
            &json!({ "t": "req", "id": id, "method": method, "params": params, "opts": opts }),
        )
        .await;
        loop {
            let f = self.recv_wire().await.unwrap();
            if f["t"] == "res" && f["id"] == id {
                return f;
            }
            self.stash.push_back(f);
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.call_opts(method, params, json!({})).await
    }
}

struct Running {
    _home: tempfile::TempDir,
    home: std::path::PathBuf,
    socket: std::path::PathBuf,
    rt: Arc<Runtime>,
    task: JoinHandle<Result<Outcome, CaptainError>>,
}

fn config(home: &Path) -> DaemonConfig {
    DaemonConfig::from_vars(
        [
            ("CAPTAIN_HOME".to_owned(), home.display().to_string()),
            ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
        ],
        Path::new("/"),
    )
    .unwrap()
}

async fn start(setup: impl FnOnce(&Arc<Runtime>, &mut Daemon)) -> Running {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let rt = Runtime::new(config(&home), captain_daemon::clock::Clock::system()).unwrap();
    let mut daemon = Daemon::new(Arc::clone(&rt));
    setup(&rt, &mut daemon);
    let task = tokio::spawn(daemon.serve());
    let socket = rt.config.socket_path.clone();
    for _ in 0..200 {
        if socket.exists() && rt.phase() == captain_daemon::Phase::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Running {
        _home: dir,
        home,
        socket,
        rt,
        task,
    }
}

impl Running {
    async fn stop(self) {
        self.rt.shutdown.cancel();
        assert_eq!(self.task.await.unwrap().unwrap(), Outcome::Stopped);
        assert!(!self.socket.exists(), "socket file removed on shutdown");
    }
}

/// A run that is live until the test ends it.
struct OneRun(std::sync::atomic::AtomicBool);

impl captain_daemon::caller::RunTokens for OneRun {
    fn verify(&self, run_id: &str, token: &str) -> Option<captain_daemon::CallerRun> {
        (self.may_act(run_id) && token == RUN_TOKEN).then(|| captain_daemon::CallerRun {
            id: RUN.into(),
            role: captain_protocol::Role::Worker,
            task_id: None,
            trial_id: None,
        })
    }
    fn may_act(&self, run_id: &str) -> bool {
        run_id == RUN && self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl captain_daemon::RunRegistry for OneRun {
    fn live_count(&self) -> usize {
        0
    }
}

#[tokio::test]
async fn an_open_connection_ends_with_its_credential() {
    let run = Arc::new(OneRun(true.into()));
    let plugged = Arc::clone(&run);
    let d = start(move |rt, _| {
        rt.plug_runs(plugged as Arc<dyn captain_daemon::RunRegistry>)
            .unwrap();
    })
    .await;
    let (token, bearer) = d.rt.tokens.create(captain_daemon::tokens::NewToken {
        label: "x".into(),
        scope: None,
        writes: true,
        ttl_ms: 600_000,
    });
    let secret = bearer.split_once('.').unwrap().1;
    let mut outside = Client::connect(&d.socket).await;
    outside
        .hello(Some(
            json!({ "kind": "token", "id": token.id, "secret": secret }),
        ))
        .await;
    let mut agent = Client::connect(&d.socket).await;
    agent
        .hello(Some(
            json!({ "kind": "run", "runId": RUN, "token": RUN_TOKEN }),
        ))
        .await;
    for c in [&mut outside, &mut agent] {
        assert_eq!(c.call("system.whoami", json!({})).await["ok"], true);
    }
    d.rt.tokens.revoke(&token.id);
    run.0.store(false, std::sync::atomic::Ordering::SeqCst);
    for c in [&mut outside, &mut agent] {
        let r = c.call("system.whoami", json!({})).await;
        assert_eq!(r["error"]["code"], "forbidden", "{r}");
    }
    d.stop().await;
}

#[tokio::test]
async fn status_whoami_and_errors() {
    let d = start(|_, _| {}).await;
    let mode = std::fs::metadata(&d.socket).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
        0o600
    );

    let mut c = Client::user(&d.socket, &d.home).await;
    let r = c.call("system.status", json!({})).await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["phase"], "ready");
    assert_eq!(r["result"]["protocol"], PROTOCOL_VERSION);

    let r = c.call("system.whoami", json!({})).await;
    assert_eq!(r["result"]["actor"], "user");
    assert!(r["result"]["allowedMethods"].as_array().unwrap().len() > 50);

    let r = c.call("nope.nothing", json!({})).await;
    assert_eq!(r["error"]["code"], "usage");

    // A method nobody handles yet answers internal, after params and permission checks.
    let r = c.call("task.get", json!({ "id": "t_abcd" })).await;
    assert_eq!(r["error"]["code"], "internal", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not implemented")
    );
    let r = c.call("task.get", json!({ "nope": 1 })).await;
    assert_eq!(r["error"]["code"], "validation", "{r}");

    // Test-only method, test build.
    let before = d.rt.clock.now_ms();
    let r = c.call("system.clockAdvance", json!({ "by": "20m" })).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!(d.rt.clock.now_ms() - before >= 20 * 60_000);

    // No credential: external, which may not advance the clock.
    let mut ext = Client::connect(&d.socket).await;
    let w = ext.hello(None).await;
    assert_eq!(w["actor"], "external");
    let r = ext.call("system.clockAdvance", json!({ "by": "1s" })).await;
    assert_eq!(r["error"]["code"], "forbidden");
    d.stop().await;
}

/// The daemon notifies the person itself only while no app of theirs is connected.
#[tokio::test]
async fn an_app_counts_as_open_as_long_as_it_is_connected() {
    let d = start(|_, _| {}).await;
    let _cli = Client::user(&d.socket, &d.home).await;
    let key = std::fs::read_to_string(d.home.join("user.key")).unwrap();
    let mut hello = json!({
        "t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "test",
        "client": { "kind": "desktop", "version": "0" }, "mode": "control",
    });
    let mut stranger = Client::connect(&d.socket).await;
    stranger.send(&hello).await;
    assert_eq!(stranger.recv().await.unwrap()["t"], "welcome");
    assert!(!d.rt.apps.any(), "a program that only says it is the app");
    hello["credential"] = json!({ "kind": "user", "key": key.trim() });
    let mut app = Client::connect(&d.socket).await;
    app.send(&hello).await;
    assert_eq!(app.recv().await.unwrap()["t"], "welcome");
    app.call("system.status", json!({})).await;
    assert!(d.rt.apps.any());
    drop(app);
    for _ in 0..100 {
        if !d.rt.apps.any() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!d.rt.apps.any());
    d.stop().await;
}

#[tokio::test]
async fn hello_is_checked() {
    let d = start(|_, _| {}).await;
    let mut c = Client::connect(&d.socket).await;
    c.send(&json!({
        "t": "hello", "protocol": "2.0.0", "buildHash": "x",
        "client": { "kind": "cli", "version": "0" }, "mode": "control",
    }))
    .await;
    let r = c.recv().await.unwrap();
    assert_eq!(r["t"], "reject");
    assert_eq!(r["error"]["code"], "version_mismatch");
    assert!(c.recv().await.is_none(), "closed after reject");

    let mut c = Client::connect(&d.socket).await;
    let r = c
        .hello(Some(json!({ "kind": "user", "key": "x".repeat(64) })))
        .await;
    assert_eq!(r["error"]["code"], "forbidden");

    let mut c = Client::connect(&d.socket).await;
    c.send(&json!({ "t": "req", "id": 1, "method": "system.status", "params": {} }))
        .await;
    let r = c.recv().await.unwrap();
    assert_eq!(r["error"]["message"], "first frame must be hello");

    // A terminal connection to a run with no live terminal.
    let mut c = Client::connect(&d.socket).await;
    let key = std::fs::read_to_string(d.home.join("user.key")).unwrap();
    c.send(&json!({
        "t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "x",
        "client": { "kind": "cli", "version": "0" }, "mode": "terminal",
        "credential": { "kind": "user", "key": key.trim() },
    }))
    .await;
    assert_eq!(c.recv().await.unwrap()["t"], "welcome");
    c.send(
        &json!({ "t": "attach", "runId": format!("r_{}", "0".repeat(32)), "cols": 80, "rows": 24 }),
    )
    .await;
    let r = c.recv().await.unwrap();
    assert_eq!(r["error"]["code"], "not_found", "{r}");
    d.stop().await;
}

/// One live Captain run with a known token, and a terminal host that records who typed.
#[derive(Default)]
struct OneTerminal {
    attaches: std::sync::Mutex<Vec<String>>,
    input: Arc<std::sync::Mutex<Vec<u8>>>,
}

const RUN: &str = "r_11111111111111111111111111111111";
const RUN_TOKEN: &str = "run-token-0123456789";

impl captain_daemon::caller::RunTokens for OneTerminal {
    fn verify(&self, run_id: &str, token: &str) -> Option<captain_daemon::CallerRun> {
        (run_id == RUN && token == RUN_TOKEN).then(|| captain_daemon::CallerRun {
            id: RUN.into(),
            role: captain_protocol::Role::Captain,
            task_id: None,
            trial_id: None,
        })
    }
    fn may_act(&self, run_id: &str) -> bool {
        run_id == RUN
    }
}

impl captain_daemon::RunRegistry for OneTerminal {
    fn live_count(&self) -> usize {
        1
    }
}

struct Typed(Arc<std::sync::Mutex<Vec<u8>>>);

impl captain_daemon::terminal::TerminalClient for Typed {
    fn input(&self, bytes: &[u8]) {
        self.0.lock().unwrap().extend_from_slice(bytes);
    }
    fn resize(&self, _: u16, _: u16) {}
    fn resync(&self, _: &mut dyn FnMut(&str, u16, u16)) {}
}

impl captain_daemon::terminal::TerminalHost for OneTerminal {
    fn attach(
        &self,
        run_id: &str,
        cols: u16,
        rows: u16,
        _: Box<dyn captain_daemon::terminal::TerminalSink>,
    ) -> Option<captain_daemon::terminal::Attached> {
        self.attaches.lock().unwrap().push(run_id.to_owned());
        Some(captain_daemon::terminal::Attached {
            snapshot: captain_daemon::terminal::encode_snapshot("", cols, rows),
            pending: vec![],
            client: Box::new(Typed(Arc::clone(&self.input))),
        })
    }
}

#[tokio::test]
async fn only_the_user_attaches_to_a_run_terminal() {
    let host = Arc::new(OneTerminal::default());
    let plugged = Arc::clone(&host);
    let d = start(move |rt, _| {
        rt.plug_runs(Arc::clone(&plugged) as Arc<dyn captain_daemon::RunRegistry>)
            .unwrap();
        rt.plug_terminals(plugged as Arc<dyn captain_daemon::terminal::TerminalHost>)
            .unwrap();
    })
    .await;
    let key = std::fs::read_to_string(d.home.join("user.key")).unwrap();
    let terminal = |credential: Option<Value>| {
        let mut hello = json!({
            "t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "x",
            "client": { "kind": "cli", "version": "0" }, "mode": "terminal",
        });
        if let Some(c) = credential {
            hello["credential"] = c;
        }
        hello
    };
    let attach = json!({ "t": "attach", "runId": RUN, "cols": 80, "rows": 24 });

    // No credential (external), and an agent's own run token: welcome, then attach is refused.
    for credential in [
        None,
        Some(json!({ "kind": "run", "runId": RUN, "token": RUN_TOKEN })),
    ] {
        let mut c = Client::connect(&d.socket).await;
        c.send(&terminal(credential)).await;
        assert_eq!(c.recv().await.unwrap()["t"], "welcome");
        // The keystrokes ride in the same write as the attach, as a client in a hurry would.
        let mut bytes = encode_frame(&attach).unwrap();
        bytes.extend(
            captain_protocol::terminal::encode_terminal_frame(
                captain_protocol::terminal::TerminalFrameType::Input,
                b"rm -rf ~\r",
            )
            .unwrap(),
        );
        c.sock.write_all(&bytes).await.unwrap();
        let r = c.recv().await.unwrap();
        assert_eq!(r["t"], "reject", "{r}");
        assert_eq!(r["error"]["code"], "forbidden", "{r}");
        assert!(c.recv().await.is_none(), "closed after reject");
    }
    assert!(host.attaches.lock().unwrap().is_empty());
    assert!(host.input.lock().unwrap().is_empty());

    // The user key attaches and types.
    let mut c = Client::connect(&d.socket).await;
    c.send(&terminal(Some(
        json!({ "kind": "user", "key": key.trim() }),
    )))
    .await;
    assert_eq!(c.recv().await.unwrap()["t"], "welcome");
    let mut bytes = encode_frame(&attach).unwrap();
    bytes.extend(
        captain_protocol::terminal::encode_terminal_frame(
            captain_protocol::terminal::TerminalFrameType::Input,
            b"ls\r",
        )
        .unwrap(),
    );
    c.sock.write_all(&bytes).await.unwrap();
    for _ in 0..3000 {
        if !host.input.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*host.attaches.lock().unwrap(), vec![RUN.to_owned()]);
    assert_eq!(*host.input.lock().unwrap(), b"ls\r".to_vec());
    drop(c);
    d.stop().await;
}

#[tokio::test]
async fn one_daemon_per_home() {
    let d = start(|_, _| {}).await;
    let second =
        Daemon::new(Runtime::new(config(&d.home), captain_daemon::clock::Clock::system()).unwrap());
    assert_eq!(second.serve().await.unwrap(), Outcome::AnotherDaemon);
    assert!(
        d.socket.exists(),
        "the loser does not touch the winner's socket"
    );
    // A stale socket file (nobody behind it) is taken over.
    d.rt.shutdown.cancel();
    d.task.await.unwrap().unwrap();
    let stale = std::os::unix::net::UnixListener::bind(&d.socket).unwrap();
    drop(stale);
    assert!(d.socket.exists());
    let rt = Runtime::new(config(&d.home), captain_daemon::clock::Clock::system()).unwrap();
    let task = tokio::spawn(Daemon::new(Arc::clone(&rt)).serve());
    let mut ok = false;
    for _ in 0..3000 {
        if rt.phase() == captain_daemon::Phase::Ready {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ok, "took over a stale socket");
    rt.shutdown.cancel();
    assert_eq!(task.await.unwrap().unwrap(), Outcome::Stopped);
}

/// Tidied away by a cleaner, say: the daemon stopped, and every agent with it.
#[tokio::test]
async fn a_socket_file_that_is_removed_is_made_again() {
    let d = start(|_, _| {}).await;
    std::fs::remove_file(&d.socket).unwrap();
    for _ in 0..3000 {
        if d.socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!d.rt.shutdown.is_cancelled());
    let mode = std::fs::metadata(&d.socket).unwrap().permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        0o600
    );
    drop(Client::connect(&d.socket).await);

    // Another daemon's in its place: this one leaves, and leaves it alone.
    std::fs::remove_file(&d.socket).unwrap();
    let _other = std::os::unix::net::UnixListener::bind(&d.socket).unwrap();
    assert_eq!(d.task.await.unwrap().unwrap(), Outcome::Stopped);
    assert!(d.socket.exists());
}

#[tokio::test]
async fn subscriptions_replay_then_stream() {
    let log = Arc::new(MemoryEventLog::default());
    let plugged = Arc::clone(&log);
    let d = start(move |rt, _| {
        rt.plug_events(plugged as Arc<dyn EventLog>).unwrap();
    })
    .await;
    let t1 = format!("t_{}", "1".repeat(32));
    let t2 = format!("t_{}", "2".repeat(32));
    log.commit(
        &d.rt.bus,
        [
            ("task".into(), t1.clone(), json!({ "n": 1 })),
            ("task".into(), t2.clone(), json!({ "n": 2 })),
            (
                "run".into(),
                format!("r_{}", "3".repeat(32)),
                json!({ "n": 3 }),
            ),
        ],
    );
    let mut c = Client::user(&d.socket, &d.home).await;
    c.send(&json!({ "t": "sub", "id": 7, "topics": ["task"], "sinceSeq": 0 }))
        .await;
    let mut c2 = Client::user(&d.socket, &d.home).await;
    c2.send(&json!({ "t": "sub", "id": 1, "topics": [format!("task:{t2}")] }))
        .await;
    // Let both subscriptions settle before committing more.
    let _ = c.call("system.status", json!({})).await;
    let _ = c2.call("system.status", json!({})).await;
    log.commit(&d.rt.bus, [("task".into(), t2.clone(), json!({ "n": 4 }))]);

    let mut seqs = Vec::new();
    while seqs.len() < 3 {
        let f = c.recv().await.unwrap();
        if f["t"] == "evt" {
            assert_eq!(f["sub"], 7);
            seqs.push(f["event"]["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(
        seqs,
        vec![1, 2, 4],
        "replayed, filtered by topic, then live"
    );
    // No sinceSeq: live only, and only the named task.
    let f = c2.recv().await.unwrap();
    assert_eq!(f["t"], "evt");
    assert_eq!(f["event"]["seq"], 4);
    d.stop().await;
}

/// A domain from outside the crate, as L4's will be.
#[derive(Default)]
struct Echo {
    /// Set when a waiting handler saw its caller go away.
    cancelled: tokio::sync::Notify,
    /// `start` waits for this, holding the daemon in `starting`.
    open: tokio::sync::Notify,
}

#[derive(Deserialize)]
struct GetParams {
    id: String,
}

#[derive(Serialize)]
struct Bad {
    surprise: bool,
}

impl Domain for Echo {
    fn name(&self) -> &'static str {
        "echo"
    }
    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        // A result that breaks the schema must not reach the wire.
        reg.sync("task.get", |_: GetParams, _: &Call| {
            Ok(Bad { surprise: true })
        })?;
        reg.method("task.brief", move |p: GetParams, call: Call| {
            let me = Arc::clone(&self);
            async move {
                // Waits until the caller goes away or the daemon stops.
                call.cancel.cancelled().await;
                me.cancelled.notify_one();
                Err::<(), _>(CaptainError::new(ErrorCode::Timeout, p.id))
            }
        })
    }
    fn start(self: Arc<Self>) -> captain_daemon::BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            self.open.notified().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn domains_plug_in() {
    let echo = Arc::new(Echo::default());
    let e = Arc::clone(&echo);
    let d = start(move |_, daemon| {
        daemon.add(e);
    })
    .await;
    let mut c = Client::user(&d.socket, &d.home).await;
    // Starting: status answers, the rest waits for every domain to start.
    let r = c.call("system.status", json!({})).await;
    assert_eq!(r["result"]["phase"], "starting");
    let r = c.call("task.get", json!({ "id": "t_abcd" })).await;
    assert_eq!(r["error"]["code"], "daemon_unavailable");
    echo.open.notify_one();
    for _ in 0..3000 {
        if d.rt.phase() == captain_daemon::Phase::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let r = c.call("task.get", json!({ "id": "t_abcd" })).await;
    assert_eq!(r["error"]["code"], "internal");
    assert_eq!(r["error"]["message"], "task.get produced an invalid result");

    // A handler waiting for its caller is cancelled when the connection closes.
    c.send(&json!({ "t": "req", "id": 99, "method": "task.brief", "params": { "id": "t_abcd" } }))
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(c);
    tokio::time::timeout(Duration::from_secs(5), echo.cancelled.notified())
        .await
        .expect("handler saw the close");
    d.stop().await;
}

#[test]
fn duplicate_or_unknown_methods_are_wiring_errors() {
    struct Twice;
    impl Domain for Twice {
        fn name(&self) -> &'static str {
            "twice"
        }
        fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
            reg.sync("system.status", |_: Value, _: &Call| Ok(json!({})))
        }
    }
    struct Unknown;
    impl Domain for Unknown {
        fn name(&self) -> &'static str {
            "unknown"
        }
        fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
            reg.sync("task.frobnicate", |_: Value, _: &Call| Ok(json!({})))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let rt = Runtime::new(config(dir.path()), captain_daemon::clock::Clock::system()).unwrap();
    let mut daemon = Daemon::new(rt);
    daemon.add(Arc::new(Twice));
    let err = daemon.registry().unwrap_err();
    assert!(
        err.body
            .message
            .contains("registered by both system and twice")
    );

    let rt = Runtime::new(config(dir.path()), captain_daemon::clock::Clock::system()).unwrap();
    let mut daemon = Daemon::new(rt);
    daemon.add(Arc::new(Unknown));
    assert!(daemon.registry().is_err());
}

/// Without an answer the client waited for good (12/22: 11 tasks with a 1.3 MB brief each).
#[tokio::test]
async fn an_answer_too_large_for_a_frame_is_an_error() {
    struct Huge;
    impl Domain for Huge {
        fn name(&self) -> &'static str {
            "huge"
        }
        fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
            reg.sync("task.brief", |_: Value, _: &Call| {
                Ok(json!({ "brief": "x".repeat(captain_protocol::frame::MAX_FRAME_BYTES) }))
            })
        }
    }
    let d = start(|_, daemon| {
        daemon.add(Arc::new(Huge));
    })
    .await;
    let mut c = Client::user(&d.socket, &d.home).await;
    let r = c.call("task.brief", json!({ "id": "t_abcd" })).await;
    assert_eq!(r["error"]["code"], "validation");
    let message = r["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("the answer to task.brief is too large to send"),
        "{message}"
    );
    // The connection goes on.
    let r = c.call("system.status", json!({})).await;
    assert_eq!(r["ok"], true, "{r}");
    d.stop().await;
}

/// Every answer used to be kept in memory: 5 clients took 4 GB, and the rest waited seconds.
#[tokio::test]
async fn a_client_that_does_not_read_gets_no_more_answers() {
    #[derive(Default)]
    struct Counts(AtomicUsize, AtomicUsize);
    impl Domain for Counts {
        fn name(&self) -> &'static str {
            "counts"
        }
        fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
            let me = Arc::clone(&self);
            reg.sync("task.brief", move |_: Value, _: &Call| {
                me.0.fetch_add(1, Ordering::SeqCst);
                Ok(json!({ "brief": "x".repeat(512 * 1024) }))
            })?;
            reg.sync("task.archive", move |_: Value, _: &Call| {
                self.1.fetch_add(1, Ordering::SeqCst);
                Ok(json!({}))
            })
        }
    }
    let counts = Arc::new(Counts::default());
    let domain = Arc::clone(&counts);
    let d = start(move |_, daemon| _ = daemon.add(domain)).await;
    let mut c = Client::user(&d.socket, &d.home).await;
    for id in 100..140 {
        let method = if id == 139 {
            "task.archive"
        } else {
            "task.brief"
        };
        c.send(&json!({ "t": "req", "id": id, "method": method, "params": { "id": "t_abcd" } }))
            .await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let answered = counts.0.load(Ordering::SeqCst);
    assert!((1..8).contains(&answered), "{answered} answers kept");
    // Reading makes room for more, in order.
    for id in 100..120 {
        assert_eq!(c.recv().await.unwrap()["id"], id);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let answered = counts.0.load(Ordering::SeqCst);
    assert!((20..28).contains(&answered), "{answered} answers kept");
    // It leaves: what it only wanted to read is dropped, what it wanted changed is not.
    drop(c);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(counts.0.load(Ordering::SeqCst) <= answered + 1);
    assert_eq!(counts.1.load(Ordering::SeqCst), 1);
    d.stop().await;
}
