// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Credit flow control on a terminal connection (protocol 1.26.0): output stops when the client's
//! credit runs out, nothing queues up, and the next grant brings one fresh snapshot.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_daemon::terminal::{Attached, TerminalClient, TerminalHost, TerminalSink};
use captain_daemon::{Daemon, DaemonConfig, Runtime};
use captain_protocol::PROTOCOL_VERSION;
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::terminal::{
    TerminalFrame, TerminalFrameDecoder, TerminalFrameType, encode_credit,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

const RUN: &str = "r_22222222222222222222222222222222";

/// A run whose output the test drives by hand, with a screen that is just a string.
#[derive(Default)]
struct Host {
    sink: Mutex<Option<Box<dyn TerminalSink>>>,
    screen: Arc<Mutex<String>>,
}

struct Client(Arc<Mutex<String>>);

impl TerminalClient for Client {
    fn input(&self, _: &[u8]) {}
    fn resize(&self, _: u16, _: u16) {}
    fn resync(&self, emit: &mut dyn FnMut(&str, u16, u16)) {
        emit(&self.0.lock().unwrap(), 80, 24);
    }
}

impl TerminalHost for Host {
    fn attach(&self, _: &str, c: u16, r: u16, sink: Box<dyn TerminalSink>) -> Option<Attached> {
        *self.sink.lock().unwrap() = Some(sink);
        Some(Attached {
            snapshot: captain_daemon::terminal::encode_snapshot("start", c, r),
            pending: vec![],
            client: Box::new(Client(Arc::clone(&self.screen))),
        })
    }
}

impl Host {
    fn print(&self, bytes: &[u8]) {
        if let Some(s) = self.sink.lock().unwrap().as_ref() {
            s.output(bytes);
        }
    }
}

struct Term {
    sock: UnixStream,
    frames: TerminalFrameDecoder,
    queue: std::collections::VecDeque<TerminalFrame>,
}

impl Term {
    async fn open(socket: &Path, home: &Path, credit: Option<u32>) -> Self {
        let key = std::fs::read_to_string(home.join("user.key")).unwrap();
        let mut sock = UnixStream::connect(socket).await.unwrap();
        let hello = json!({
            "t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "x",
            "client": { "kind": "cli", "version": "0" }, "mode": "terminal",
            "credential": { "kind": "user", "key": key.trim() },
        });
        let mut attach = json!({ "t": "attach", "runId": RUN, "cols": 80, "rows": 24 });
        if let Some(c) = credit {
            attach["credit"] = json!(c);
        }
        let mut out = encode_frame(&hello).unwrap();
        out.extend(encode_frame(&attach).unwrap());
        sock.write_all(&out).await.unwrap();
        let mut dec = FrameDecoder::default();
        let mut buf = [0u8; 4096];
        let welcome = loop {
            if let Some(m) = dec.next_message().unwrap() {
                break m;
            }
            let n = sock.read(&mut buf).await.unwrap();
            dec.feed(&buf[..n]);
        };
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        let mut frames = TerminalFrameDecoder::default();
        let queue = frames.push(&dec.take_rest()).unwrap().into();
        let mut t = Self {
            sock,
            frames,
            queue,
        };
        let first = t.next().await.unwrap();
        assert_eq!(first.kind, TerminalFrameType::Snapshot);
        t
    }

    /// The next frame, or `None` if nothing comes within 300 ms.
    async fn next(&mut self) -> Option<TerminalFrame> {
        let mut buf = [0u8; 4096];
        loop {
            if let Some(f) = self.queue.pop_front() {
                return Some(f);
            }
            let n = tokio::time::timeout(Duration::from_millis(300), self.sock.read(&mut buf))
                .await
                .ok()?
                .unwrap();
            self.queue.extend(self.frames.push(&buf[..n]).unwrap());
        }
    }

    async fn grant(&mut self, n: u32) {
        self.sock.write_all(&encode_credit(n)).await.unwrap();
    }
}

async fn start(host: Arc<Host>) -> (tempfile::TempDir, Arc<Runtime>, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = DaemonConfig::from_vars(
        [
            ("CAPTAIN_HOME".to_owned(), dir.path().display().to_string()),
            ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
        ],
        Path::new("/"),
    )
    .unwrap();
    let rt = Runtime::new(cfg, captain_daemon::clock::Clock::system()).unwrap();
    rt.plug_terminals(host as Arc<dyn TerminalHost>).unwrap();
    let daemon = Daemon::new(Arc::clone(&rt));
    tokio::spawn(daemon.serve());
    let socket = rt.config.socket_path.clone();
    for _ in 0..3000 {
        if socket.exists() && rt.phase() == captain_daemon::Phase::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (dir, rt, socket)
}

#[tokio::test]
async fn a_starved_client_gets_the_latest_screen_not_the_backlog() {
    let host = Arc::new(Host::default());
    let (dir, rt, socket) = start(Arc::clone(&host)).await;
    // 5 bytes of credit go on the "start" snapshot: 10 left.
    let mut t = Term::open(&socket, dir.path(), Some(15)).await;

    host.print(b"aaaaaaaa");
    assert_eq!(t.next().await.unwrap().payload, b"aaaaaaaa");
    host.print(b"bbbbbbbb");
    assert_eq!(t.next().await.unwrap().payload, b"bbbbbbbb", "may overdraw");
    for _ in 0..100 {
        host.print(b"dropped ");
    }
    assert!(t.next().await.is_none(), "out of credit: nothing is sent");

    *host.screen.lock().unwrap() = "latest".to_owned();
    t.grant(5).await;
    assert!(t.next().await.is_none(), "still in debt (-6 + 5)");
    t.grant(100).await;
    let snap = t.next().await.unwrap();
    assert_eq!(snap.kind, TerminalFrameType::Snapshot);
    assert!(snap.payload.ends_with(b"latest"));
    host.print(b"live");
    assert_eq!(t.next().await.unwrap().payload, b"live");
    rt.shutdown.cancel();
}

#[tokio::test]
async fn without_credit_output_is_unmetered() {
    let host = Arc::new(Host::default());
    let (dir, rt, socket) = start(Arc::clone(&host)).await;
    let mut t = Term::open(&socket, dir.path(), None).await;
    for _ in 0..3 {
        host.print(&[b'x'; 1000]);
        assert_eq!(t.next().await.unwrap().payload.len(), 1000);
    }
    t.grant(1).await;
    host.print(b"y");
    assert_eq!(
        t.next().await.unwrap().payload,
        b"y",
        "a stray grant is ignored"
    );
    rt.shutdown.cancel();
}
