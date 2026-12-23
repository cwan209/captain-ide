// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A client that asks and does not read. Every answer used to be kept in memory: 5 such clients
//! took 4 GB, and the others waited seconds (exploratory LD54, 12/23).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use captain_daemon::clock::Clock;
use captain_daemon::{Call, Daemon, DaemonConfig, Domain, Phase, Registry, Runtime};
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

#[derive(Default)]
struct Counts {
    reads: AtomicUsize,
    changes: AtomicUsize,
}

impl Domain for Counts {
    fn name(&self) -> &'static str {
        "counts"
    }
    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("task.brief", move |_: Value, _: &Call| {
            me.reads.fetch_add(1, Ordering::SeqCst);
            Ok(json!({ "brief": "x".repeat(512 * 1024) }))
        })?;
        reg.sync("task.archive", move |_: Value, _: &Call| {
            self.changes.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        })
    }
}

async fn next(sock: &mut UnixStream, dec: &mut FrameDecoder) -> Value {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if let Some(frame) = dec.next_message().unwrap() {
            return frame;
        }
        let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut buf))
            .await
            .expect("no frame within 5 s")
            .unwrap();
        assert!(n > 0, "the daemon hung up");
        dec.feed(&buf[..n]);
    }
}

#[tokio::test]
async fn a_client_that_does_not_read_gets_no_more_answers() {
    let home = tempfile::tempdir().unwrap();
    let vars = [
        ("CAPTAIN_HOME".to_owned(), home.path().display().to_string()),
        ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
    ];
    let config = DaemonConfig::from_vars(vars, home.path()).unwrap();
    let rt = Runtime::new(config, Clock::system()).unwrap();
    let counts = Arc::new(Counts::default());
    let mut daemon = Daemon::new(Arc::clone(&rt));
    daemon.add(Arc::<Counts>::clone(&counts));
    let serving = tokio::spawn(daemon.serve());
    while rt.phase() != Phase::Ready {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let mut sock = UnixStream::connect(&rt.config.socket_path).await.unwrap();
    let mut dec = FrameDecoder::default();
    let key = std::fs::read_to_string(home.path().join("user.key")).unwrap();
    let hello = json!({
        "t": "hello",
        "protocol": PROTOCOL_VERSION,
        "buildHash": "test",
        "client": { "kind": "cli", "version": "0" },
        "mode": "control",
        "credential": { "kind": "user", "key": key.trim() },
    });
    sock.write_all(&encode_frame(&hello).unwrap())
        .await
        .unwrap();
    assert_eq!(next(&mut sock, &mut dec).await["t"], "welcome");
    for id in 0..40 {
        let method = if id == 39 {
            "task.archive"
        } else {
            "task.brief"
        };
        let req = json!({ "t": "req", "id": id, "method": method, "params": { "id": "t_abcd" } });
        sock.write_all(&encode_frame(&req).unwrap()).await.unwrap();
    }
    let answered = || async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        counts.reads.load(Ordering::SeqCst)
    };
    let n = answered().await;
    assert!((1..8).contains(&n), "{n} answers kept");

    // Reading makes room for more, in order.
    for id in 0..20 {
        assert_eq!(next(&mut sock, &mut dec).await["id"], id);
    }
    let n = answered().await;
    assert!((20..28).contains(&n), "{n} answers kept");

    // It leaves: what it only wanted to read is dropped, what it wanted changed is not.
    drop(sock);
    assert!(answered().await <= n + 1);
    assert_eq!(counts.changes.load(Ordering::SeqCst), 1);
    rt.shutdown.cancel();
    serving.await.unwrap().unwrap();
}
