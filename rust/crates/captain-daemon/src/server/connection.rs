//! One client connection: hello/welcome, then either control frames (req/res, sub/unsub) or a
//! terminal stream. The transport is any
//! byte stream: the Unix socket, or a WebSocket from the browser shell carrying the same frames.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::terminal::{
    TerminalFrameDecoder, TerminalFrameType, decode_credit, decode_resize, encode_terminal_frame,
};
use captain_protocol::{
    Api, CaptainError, ErrorBody, ErrorCode, PROTOCOL_VERSION, Role, is_compatible_protocol,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::bus::Subscription;
use crate::caller::{Caller, Credential, identify, still_valid};
use crate::dispatch::Dispatcher;
use crate::domain::CallOptions;
use crate::domains::absent::AppHere;
use crate::events::{Committed, PAGE, PublishedEvent};
use crate::runtime::Runtime;
use crate::terminal::{TerminalClient, TerminalSink, encode_snapshot};

use super::credit::{Flow, snapshot_screen_len};

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// A client this far behind is dropped (`lagged`) and resubscribes or re-attaches (§9.1).
pub const MAX_BACKLOG: usize = 1024 * 1024;

/// Whether a browser page's `confirmed` counts: only if the person confirmed this method on the
/// daemon's confirm page (§22.6), since an XSS controls the page.
pub type ConfirmGrant = Arc<dyn Fn(&str, &Value) -> bool + Send + Sync>;

#[derive(Default, Clone)]
pub struct ConnectionOptions {
    /// Already authenticated by the transport (the browser shell's cookie). The hello's
    /// credential is then ignored; the protocol version is still checked.
    pub preauthenticated: Option<Caller>,
    pub confirm_grant: Option<ConfirmGrant>,
}

impl std::fmt::Debug for ConnectionOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionOptions")
            .field("preauthenticated", &self.preauthenticated)
            .field("confirm_grant", &self.confirm_grant.is_some())
            .finish()
    }
}

#[derive(Debug, Deserialize)]
struct Client {
    kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum ClientFrame {
    Hello {
        protocol: String,
        credential: Option<Credential>,
        client: Client,
        mode: Mode,
    },
    Req {
        id: u64,
        method: String,
        params: Value,
        #[serde(default)]
        opts: CallOptions,
    },
    Sub {
        id: u64,
        topics: Vec<String>,
        #[serde(rename = "sinceSeq")]
        since_seq: Option<u64>,
    },
    Unsub {
        id: u64,
    },
    #[serde(rename_all = "camelCase")]
    Attach {
        run_id: String,
        cols: u16,
        rows: u16,
        #[serde(default)]
        credit: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Control,
    Terminal,
}

enum Out {
    Bytes(Vec<u8>),
    /// Flush what is queued, then close.
    End,
}

/// The connection's write side: a queue drained by one writer task, with the queued byte count
/// as the backpressure signal.
#[derive(Clone)]
struct Outbox {
    tx: mpsc::UnboundedSender<Out>,
    queued: Arc<AtomicUsize>,
    /// Told after each frame the peer took.
    drained: Arc<Notify>,
    ended: Arc<AtomicBool>,
}

impl Outbox {
    fn bytes(&self, b: Vec<u8>) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        self.queued.fetch_add(b.len(), Ordering::SeqCst);
        let _ = self.tx.send(Out::Bytes(b));
    }

    fn frame(&self, frame: &Value) {
        match encode_frame(frame) {
            Ok(b) => self.bytes(b),
            Err(e) => tracing::error!(error = %e, "could not encode a server frame"),
        }
    }

    /// A call's answer. One that can't be sent becomes an error: the client waits for a frame with
    /// this id, for good if none comes.
    fn answer(&self, id: u64, method: &str, result: Result<Value, ErrorBody>) {
        let frame = match result {
            Ok(result) => json!({ "t": "res", "id": id, "ok": true, "result": result }),
            Err(error) => json!({ "t": "res", "id": id, "ok": false, "error": error }),
        };
        match encode_frame(&frame) {
            Ok(b) => self.bytes(b),
            Err(e) => {
                tracing::error!(error = %e, method, "could not send an answer");
                let error = CaptainError::new(
                    e.code(),
                    format!(
                        "the answer to {method} is too large to send: {}",
                        e.body.message
                    ),
                )
                .with_hint("ask for less: one task, a smaller limit or, for task.tree, maxText");
                self.frame(&json!({ "t": "res", "id": id, "ok": false, "error": error.body }));
            }
        }
    }

    fn terminal(&self, kind: TerminalFrameType, payload: &[u8]) {
        match encode_terminal_frame(kind, payload) {
            Ok(b) => self.bytes(b),
            Err(e) => tracing::error!(error = %e, "could not encode a terminal frame"),
        }
    }

    fn end(&self) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            let _ = self.tx.send(Out::End);
        }
    }

    fn backlog(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// Waits until the peer has read most of what is queued for it. A peer that asks and does not
    /// read would otherwise have every answer kept in memory.
    async fn room(&self, closed: &CancellationToken) {
        while self.backlog() > MAX_BACKLOG && !closed.is_cancelled() {
            tokio::select! {
                () = self.drained.notified() => {}
                () = closed.cancelled() => {}
            }
        }
    }

    fn reject(&self, error: &ErrorBody) {
        self.frame(&json!({ "t": "reject", "error": error }));
        self.end();
    }
}

struct Sub {
    stop: CancellationToken,
    _listener: Subscription,
}

enum State {
    Hello,
    Control(Caller),
    /// Terminal mode, waiting for `attach`; keeps who said hello so attach can be refused.
    Attach(Caller),
    Terminal(TerminalState),
    Closed,
}

struct TerminalState {
    decoder: TerminalFrameDecoder,
    client: Box<dyn TerminalClient>,
    flow: Option<Arc<Flow>>,
}

/// The connection's read side: chunks of bytes, in order. `None` is end of stream.
pub trait ChunkReader: Send {
    fn read_chunk(&mut self) -> impl Future<Output = Option<Vec<u8>>> + Send;
}

/// The connection's write side: each call carries exactly one encoded frame, so a message-based
/// transport (the browser's WebSocket) sends one message per frame, as the TS daemon does.
pub trait FrameWriter: Send + 'static {
    /// False when the peer is gone.
    fn write_frame(&mut self, bytes: Vec<u8>) -> impl Future<Output = bool> + Send;
    fn close(self) -> impl Future<Output = ()> + Send;
}

/// A byte stream (the Unix socket) as a [`ChunkReader`].
#[derive(Debug)]
pub struct IoReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R> IoReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buf: vec![0u8; 64 * 1024],
        }
    }
}

impl<R: AsyncRead + Unpin + Send> ChunkReader for IoReader<R> {
    async fn read_chunk(&mut self) -> Option<Vec<u8>> {
        match self.inner.read(&mut self.buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => self.buf.get(..n).map(<[u8]>::to_vec),
        }
    }
}

/// A byte stream (the Unix socket) as a [`FrameWriter`].
#[derive(Debug)]
pub struct IoWriter<W>(pub W);

impl<W: AsyncWrite + Unpin + Send + 'static> FrameWriter for IoWriter<W> {
    async fn write_frame(&mut self, bytes: Vec<u8>) -> bool {
        self.0.write_all(&bytes).await.is_ok()
    }

    async fn close(mut self) {
        let _ = self.0.flush().await;
        let _ = self.0.shutdown().await;
    }
}

/// Serve one byte-stream connection until either side closes it.
pub async fn serve_connection<R, W>(
    reader: R,
    writer: W,
    rt: Arc<Runtime>,
    dispatcher: Dispatcher,
    opts: ConnectionOptions,
) where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send + 'static,
{
    serve_transport(
        IoReader::new(reader),
        IoWriter(writer),
        rt,
        dispatcher,
        opts,
    )
    .await;
}

/// Serve one connection over any transport until either side closes it.
pub async fn serve_transport<R: ChunkReader, W: FrameWriter>(
    mut reader: R,
    mut writer: W,
    rt: Arc<Runtime>,
    dispatcher: Dispatcher,
    opts: ConnectionOptions,
) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Out>();
    let outbox = Outbox {
        tx,
        queued: Arc::new(AtomicUsize::new(0)),
        drained: Arc::new(Notify::new()),
        ended: Arc::new(AtomicBool::new(false)),
    };
    let queued = Arc::clone(&outbox.queued);
    let drained = Arc::clone(&outbox.drained);
    let writer_task = tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            match out {
                Out::Bytes(b) => {
                    let n = b.len();
                    if !writer.write_frame(b).await {
                        break;
                    }
                    queued.fetch_sub(n, Ordering::SeqCst);
                    drained.notify_one();
                }
                Out::End => break,
            }
        }
        writer.close().await;
    });

    // Aborts handlers still waiting for this caller, such as a permission hook Claude has killed.
    let closed = rt.shutdown.child_token();
    // Requests on one connection answer in order; callers rely on it for read-your-writes.
    let (req_tx, mut req_rx) =
        mpsc::unbounded_channel::<(Caller, u64, String, Value, CallOptions)>();
    let req_outbox = outbox.clone();
    let req_cancel = closed.clone();
    let credentials = Arc::clone(&rt);
    let req_task = tokio::spawn(async move {
        while let Some((caller, id, method, params, opts)) = req_rx.recv().await {
            req_outbox.room(&req_cancel).await;
            // Nobody is left to read this answer. A change that was asked for is still made.
            if req_cancel.is_cancelled() && !changes_something(&method) {
                continue;
            }
            let answer =
                match still_valid(&caller, credentials.runs().as_ref(), &credentials.tokens) {
                    Ok(()) => {
                        dispatcher
                            .dispatch(&caller, &method, params, opts, req_cancel.clone())
                            .await
                    }
                    Err(e) => Err(*e.body),
                };
            req_outbox.answer(id, &method, answer);
        }
    });

    let mut conn = Conn {
        rt,
        opts,
        outbox: outbox.clone(),
        json: FrameDecoder::default(),
        state: State::Hello,
        subs: HashMap::new(),
        app: None,
        req_tx,
    };
    let hello_deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    loop {
        let read = if matches!(conn.state, State::Hello) {
            let Ok(r) = tokio::time::timeout_at(hello_deadline, reader.read_chunk()).await else {
                outbox.reject(&usage("no hello within 5 s"));
                break;
            };
            r
        } else {
            tokio::select! {
                r = reader.read_chunk() => r,
                () = closed.cancelled() => break,
            }
        };
        let Some(chunk) = read else { break };
        if let Err(e) = conn.on_bytes(&chunk) {
            tracing::warn!(error = %e, "connection protocol error");
            outbox.reject(&e.body);
        }
        if matches!(conn.state, State::Closed) || outbox.ended.load(Ordering::SeqCst) {
            break;
        }
    }
    closed.cancel();
    for (_, s) in conn.subs.drain() {
        s.stop.cancel();
    }
    // Dropping the terminal client detaches it.
    conn.state = State::Closed;
    // Closing the queue ends the request task once the call in flight sees `closed` and returns;
    // aborting it instead would drop that call before it could clean up.
    drop(conn);
    drop(req_task);
    outbox.end();
    let _ = writer_task.await;
}

struct Conn {
    rt: Arc<Runtime>,
    opts: ConnectionOptions,
    outbox: Outbox,
    json: FrameDecoder,
    state: State,
    subs: HashMap<u64, Sub>,
    /// Set when the client is the desktop app.
    app: Option<AppHere>,
    req_tx: mpsc::UnboundedSender<(Caller, u64, String, Value, CallOptions)>,
}

fn changes_something(method: &str) -> bool {
    !Api::get().is_ok_and(|api| api.method(method).is_ok_and(|spec| !spec.mutates))
}

fn usage(message: &str) -> ErrorBody {
    *CaptainError::new(ErrorCode::Usage, message).body
}

impl Conn {
    fn on_bytes(&mut self, chunk: &[u8]) -> Result<(), CaptainError> {
        if let State::Terminal(t) = &mut self.state {
            let frames = t.decoder.push(chunk)?;
            return self.on_terminal_frames(frames);
        }
        self.json.feed(chunk);
        // A frame may switch the mode; after that the remaining bytes are not JSON frames.
        while matches!(
            self.state,
            State::Hello | State::Control(_) | State::Attach(_)
        ) {
            let Some(msg) = self.json.next_message()? else {
                break;
            };
            self.on_json(msg)?;
        }
        Ok(())
    }

    fn parse(msg: Value) -> Result<ClientFrame, CaptainError> {
        Api::get()?.check_client_frame(&msg)?;
        serde_json::from_value(msg)
            .map_err(|e| CaptainError::new(ErrorCode::Usage, format!("malformed frame: {e}")))
    }

    fn fail(&mut self, error: &ErrorBody) {
        self.outbox.reject(error);
        self.state = State::Closed;
    }

    fn on_json(&mut self, msg: Value) -> Result<(), CaptainError> {
        match std::mem::replace(&mut self.state, State::Closed) {
            State::Hello => {
                let Ok(ClientFrame::Hello {
                    protocol,
                    credential,
                    client,
                    mode,
                }) = Self::parse(msg)
                else {
                    self.fail(&usage("first frame must be hello"));
                    return Ok(());
                };
                // Same major is enough: within it the protocol only adds.
                if !is_compatible_protocol(PROTOCOL_VERSION, &protocol) {
                    self.fail(
                        &CaptainError::new(
                            ErrorCode::VersionMismatch,
                            format!("daemon speaks protocol {PROTOCOL_VERSION}, client {protocol}"),
                        )
                        .with_hint("restart the daemon or use the capi CLI installed with it")
                        .with_data(json!({ "daemon": PROTOCOL_VERSION, "client": protocol }))
                        .body,
                    );
                    return Ok(());
                }
                let caller = match &self.opts.preauthenticated {
                    Some(c) => Ok(c.clone()),
                    None => identify(
                        credential.as_ref(),
                        &self.rt.user_key,
                        self.rt.runs().as_ref(),
                        &self.rt.tokens,
                    ),
                };
                let caller = match caller {
                    Ok(c) => c,
                    Err(e) => {
                        self.fail(&e.body);
                        return Ok(());
                    }
                };
                // A differing buildHash is reported, not refused: the client decides.
                self.outbox.frame(&json!({
                    "t": "welcome",
                    "protocol": PROTOCOL_VERSION,
                    "buildHash": self.rt.config.build_hash,
                    "actor": caller.actor,
                    "daemonEpoch": self.rt.epoch(),
                }));
                if client.kind == "desktop" && caller.kind == Role::User {
                    self.app = Some(self.rt.apps.enter());
                }
                self.state = match mode {
                    Mode::Control => State::Control(caller),
                    Mode::Terminal => State::Attach(caller),
                };
                Ok(())
            }
            State::Attach(caller) => {
                let Ok(ClientFrame::Attach {
                    run_id,
                    cols,
                    rows,
                    credit,
                }) = Self::parse(msg)
                else {
                    self.fail(&usage("terminal connections must attach first"));
                    return Ok(());
                };
                // A run's terminal takes keystrokes as the person: an agent (its run token) or an
                // unauthenticated process on the socket must not type into Captain's or another
                // run's terminal. The browser shell's connections are preauthenticated as user.
                if caller.kind != Role::User {
                    self.fail(
                        &CaptainError::new(
                            ErrorCode::Forbidden,
                            "only the user may attach to a run's terminal",
                        )
                        .body,
                    );
                    return Ok(());
                }
                self.attach(&run_id, cols, rows, credit)
            }
            State::Control(caller) => {
                let Ok(frame) = Self::parse(msg) else {
                    self.fail(&usage("malformed frame"));
                    return Ok(());
                };
                self.state = State::Control(caller.clone());
                self.on_control(caller, frame);
                Ok(())
            }
            s @ (State::Terminal(_) | State::Closed) => {
                self.state = s;
                Ok(())
            }
        }
    }

    fn on_control(&mut self, caller: Caller, frame: ClientFrame) {
        match frame {
            ClientFrame::Req {
                id,
                method,
                params,
                mut opts,
            } => {
                if opts.confirmed
                    && let Some(grant) = &self.opts.confirm_grant
                    && !grant(&method, &params)
                {
                    opts.confirmed = false;
                }
                let _ = self.req_tx.send((caller, id, method, params, opts));
            }
            ClientFrame::Sub {
                id,
                topics,
                since_seq,
            } => {
                if let Some(old) = self.subs.remove(&id) {
                    old.stop.cancel();
                }
                let sub = self.subscribe(id, topics, since_seq);
                self.subs.insert(id, sub);
            }
            ClientFrame::Unsub { id } => {
                if let Some(old) = self.subs.remove(&id) {
                    old.stop.cancel();
                }
            }
            ClientFrame::Hello { .. } => self.fail(&usage("unexpected hello")),
            ClientFrame::Attach { .. } => self.fail(&usage("unexpected attach")),
        }
    }

    /// Replay what the client missed, then forward live batches. Live events that arrive during
    /// the replay are skipped by seq, so nothing is sent twice. A client too far behind gets
    /// `lagged` and resubscribes from `lastSeq`.
    fn subscribe(&self, id: u64, topics: Vec<String>, since_seq: Option<u64>) -> Sub {
        let stop = self.outbox_stop();
        let (tx, mut rx) = mpsc::unbounded_channel::<Arc<[PublishedEvent]>>();
        // Listen first, so nothing committed during the replay is missed.
        let listener = self.rt.bus.on(move |c: &Committed| {
            let _ = tx.send(Arc::clone(&c.0));
        });
        let outbox = self.outbox.clone();
        let rt = Arc::clone(&self.rt);
        let task_stop = stop.clone();
        tokio::spawn(async move {
            let mut last_sent = since_seq.unwrap_or(0);
            let forward = |e: &PublishedEvent, last_sent: &mut u64| -> bool {
                if e.seq <= *last_sent {
                    return true;
                }
                *last_sent = e.seq;
                if !topics.iter().any(|t| e.matches(t)) {
                    return true;
                }
                if outbox.backlog() > MAX_BACKLOG {
                    outbox.frame(&json!({ "t": "lagged", "sub": id, "lastSeq": e.seq - 1 }));
                    return false;
                }
                outbox.frame(&json!({ "t": "evt", "sub": id, "event": *e.json }));
                true
            };
            if since_seq.is_some() {
                loop {
                    if task_stop.is_cancelled() {
                        return;
                    }
                    let log = Arc::clone(rt.events());
                    let since = last_sent;
                    let page = match tokio::task::spawn_blocking(move || log.read(since)).await {
                        Ok(Ok(page)) => page,
                        Ok(Err(e)) => {
                            tracing::error!(error = %e, "event replay failed");
                            return;
                        }
                        Err(_) => return,
                    };
                    let full = page.len() >= PAGE;
                    for e in &page {
                        if !forward(e, &mut last_sent) {
                            return;
                        }
                    }
                    if !full {
                        break;
                    }
                }
            }
            loop {
                tokio::select! {
                    () = task_stop.cancelled() => return,
                    batch = rx.recv() => {
                        let Some(batch) = batch else { return };
                        for e in batch.iter() {
                            if !forward(e, &mut last_sent) {
                                return;
                            }
                        }
                    }
                }
            }
        });
        Sub {
            stop,
            _listener: listener,
        }
    }

    fn outbox_stop(&self) -> CancellationToken {
        self.rt.shutdown.child_token()
    }

    fn attach(
        &mut self,
        run_id: &str,
        cols: u16,
        rows: u16,
        credit: Option<u32>,
    ) -> Result<(), CaptainError> {
        let flow = credit.map(|c| Arc::new(Flow::new(c)));
        let sink = Box::new(Sink {
            outbox: self.outbox.clone(),
            flow: flow.clone(),
        });
        let Some(attached) = self.rt.terminals().attach(run_id, cols, rows, sink) else {
            self.fail(
                &CaptainError::new(
                    ErrorCode::NotFound,
                    format!("run {run_id} has no live terminal"),
                )
                .body,
            );
            return Ok(());
        };
        // The snapshot carries its size; the client resizes to it before writing.
        self.outbox
            .terminal(TerminalFrameType::Snapshot, &attached.snapshot);
        if !attached.pending.is_empty() {
            self.outbox
                .terminal(TerminalFrameType::Output, &attached.pending);
        }
        if let Some(f) = &flow {
            f.charge(snapshot_screen_len(&attached.snapshot) + attached.pending.len());
        }
        self.state = State::Terminal(TerminalState {
            decoder: TerminalFrameDecoder::default(),
            client: attached.client,
            flow,
        });
        let rest = self.json.take_rest();
        if rest.is_empty() {
            Ok(())
        } else {
            self.on_bytes(&rest)
        }
    }

    fn on_terminal_frames(
        &mut self,
        frames: Vec<captain_protocol::terminal::TerminalFrame>,
    ) -> Result<(), CaptainError> {
        let State::Terminal(t) = &self.state else {
            return Ok(());
        };
        for f in frames {
            match f.kind {
                TerminalFrameType::Input => t.client.input(&f.payload),
                TerminalFrameType::Resize => {
                    let (cols, rows) = decode_resize(&f.payload)?;
                    t.client.resize(cols, rows);
                }
                TerminalFrameType::Credit => {
                    if let Some(flow) = &t.flow
                        && flow.grant(decode_credit(&f.payload)?)
                    {
                        resync(&*t.client, flow, &self.outbox);
                    }
                }
                TerminalFrameType::Detach => {
                    self.state = State::Closed;
                    self.outbox.end();
                    return Ok(());
                }
                TerminalFrameType::Snapshot
                | TerminalFrameType::Output
                | TerminalFrameType::Lagged
                | TerminalFrameType::Ended => {}
            }
        }
        Ok(())
    }
}

/// A starved client's fresh screen. Under the run's view lock, so output can't slip in between.
fn resync(client: &dyn TerminalClient, flow: &Flow, outbox: &Outbox) {
    client.resync(&mut |screen, cols, rows| {
        if flow.starved() {
            outbox.terminal(
                TerminalFrameType::Snapshot,
                &encode_snapshot(screen, cols, rows),
            );
            flow.resynced(screen.len());
        }
    });
}

struct Sink {
    outbox: Outbox,
    flow: Option<Arc<Flow>>,
}

impl TerminalSink for Sink {
    fn output(&self, bytes: &[u8]) {
        if self.flow.as_ref().is_some_and(|f| !f.take(bytes.len())) {
            return;
        }
        if self.outbox.backlog() > MAX_BACKLOG {
            self.outbox.terminal(TerminalFrameType::Lagged, &[]);
            self.outbox.end();
            return;
        }
        self.outbox.terminal(TerminalFrameType::Output, bytes);
    }

    fn ended(&self, exit_code: Option<i32>, stopped_by_us: bool) {
        let state = if stopped_by_us { "killed" } else { "exited" };
        let payload = json!({ "state": state, "exitCode": exit_code }).to_string();
        self.outbox
            .terminal(TerminalFrameType::Ended, payload.as_bytes());
        self.outbox.end();
    }
}
