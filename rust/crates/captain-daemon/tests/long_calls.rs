// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The app has one connection. While a check that the person had asked for again ran its commands,
//! the app heard of nothing else and said that the daemon did not answer (exploration, 12/24).

use std::sync::Arc;
use std::time::Duration;

use captain_daemon::clock::Clock;
use captain_daemon::{Call, Daemon, DaemonConfig, Domain, Phase, Registry, Runtime};
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Notify;

/// These calls last until the test opens the gate.
#[derive(Default)]
struct Slow(Arc<Notify>);

impl Domain for Slow {
    fn name(&self) -> &'static str {
        "slow"
    }
    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        for method in [
            "task.verify",
            "run.start",
            "task.improve",
            "agents.list",
            "trial.start",
            "task.archive",
            "run.send",
        ] {
            let gate = Arc::clone(&self.0);
            reg.method(method, move |_: Value, _: Call| {
                let gate = Arc::clone(&gate);
                async move {
                    gate.notified().await;
                    Ok(json!({}))
                }
            })?;
        }
        reg.sync("task.brief", |_: Value, _: &Call| Ok(json!({"brief": "b"})))
    }
}

struct Client(UnixStream, FrameDecoder);

impl Client {
    async fn send(&mut self, frame: &Value) {
        self.0
            .write_all(&encode_frame(frame).unwrap())
            .await
            .unwrap();
    }

    async fn ask(&mut self, id: u64, method: &str, params: &Value) {
        self.send(&json!({"t": "req", "id": id, "method": method, "params": params}))
            .await;
    }

    /// The id of the next answer; none within a moment.
    async fn next(&mut self) -> Option<u64> {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if let Some(frame) = self.1.next_message().unwrap() {
                return Some(frame["id"].as_u64().unwrap_or_default());
            }
            let read = self.0.read(&mut buf);
            let n = tokio::time::timeout(Duration::from_millis(500), read)
                .await
                .ok()?
                .unwrap();
            assert!(n > 0, "the daemon hung up");
            self.1.feed(&buf[..n]);
        }
    }
}

#[tokio::test]
async fn a_long_call_holds_up_no_other_and_words_keep_their_order() {
    let home = tempfile::tempdir().unwrap();
    let vars = [
        ("CAPTAIN_HOME".to_owned(), home.path().display().to_string()),
        ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
    ];
    let config = DaemonConfig::from_vars(vars, home.path()).unwrap();
    let rt = Runtime::new(config, Clock::system()).unwrap();
    let slow = Arc::new(Slow::default());
    let gate = Arc::clone(&slow.0);
    let mut daemon = Daemon::new(Arc::clone(&rt));
    daemon.add(slow);
    let serving = tokio::spawn(daemon.serve());
    while rt.phase() != Phase::Ready {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let sock = UnixStream::connect(&rt.config.socket_path).await.unwrap();
    let mut c = Client(sock, FrameDecoder::default());
    let key = std::fs::read_to_string(home.path().join("user.key")).unwrap();
    c.send(&json!({
        "t": "hello",
        "protocol": PROTOCOL_VERSION,
        "buildHash": "test",
        "client": { "kind": "cli", "version": "0" },
        "mode": "control",
        "credential": { "kind": "user", "key": key.trim() },
    }))
    .await;
    assert_eq!(c.next().await, Some(0), "no welcome");
    let brief = json!({"id": "t_abcd"});
    // A model picks lessons for a run that starts (TQ97), and one looks for what could go better
    // (HS187); the settings ask the agents' programs whether they are signed in.
    for (method, params) in [
        ("task.verify", json!({"id": "t_abcd"})),
        ("run.start", json!({"taskId": "t_abcd"})),
        ("task.improve", json!({"id": "t_abcd"})),
        ("agents.list", json!({})),
        // Each version of an eval gets its dependencies installed first (HS188).
        ("trial.start", json!({"taskId": "t_abcd"})),
        ("task.archive", json!({"id": "t_abcd"})),
    ] {
        c.ask(1, method, &params).await;
        c.ask(2, "task.brief", &brief).await;
        assert_eq!(c.next().await, Some(2), "{method}");
        gate.notify_one();
        assert_eq!(c.next().await, Some(1), "{method}");
    }

    c.ask(3, "run.send", &json!({"id": "r_abcd", "text": "hi"}))
        .await;
    c.ask(4, "task.brief", &brief).await;
    assert_eq!(c.next().await, None);
    gate.notify_one();
    assert_eq!(c.next().await, Some(3));
    assert_eq!(c.next().await, Some(4));

    rt.shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(10), serving).await;
}
