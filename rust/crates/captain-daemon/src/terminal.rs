//! What a terminal connection (hello mode `terminal`, then `attach`) needs from whoever owns the
//! ptys. The runs domain implements it over captain-mux; until then [`NoTerminals`] answers every
//! attach with `not_found`.

/// Where a run's terminal output goes for one attached client.
pub trait TerminalSink: Send + Sync {
    fn output(&self, bytes: &[u8]);
    /// The run's process ended. The connection closes after this.
    fn ended(&self, exit_code: Option<i32>, stopped_by_us: bool);
}

/// One client's attachment to a run's terminal. Dropping it detaches.
pub trait TerminalClient: Send {
    /// Typed bytes; dropped unless the run is taken over (TECH_DESIGN §6.2).
    fn input(&self, bytes: &[u8]);
    /// The pty takes the smallest size among attached clients (tmux's default).
    fn resize(&self, cols: u16, rows: u16);
    /// Calls `emit` with the screen as ANSI and its size, under the lock output is fanned out
    /// under: a credit client's fresh snapshot (`server/credit.rs`).
    fn resync(&self, emit: &mut dyn FnMut(&str, u16, u16));
}

pub struct Attached {
    /// The `snapshot` terminal frame's payload: the screen as it is now, with its size.
    pub snapshot: Vec<u8>,
    /// Output produced after the snapshot was taken and before the sink was installed.
    pub pending: Vec<u8>,
    pub client: Box<dyn TerminalClient>,
}

impl std::fmt::Debug for Attached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attached")
            .field("snapshot", &self.snapshot.len())
            .field("pending", &self.pending.len())
            .finish_non_exhaustive()
    }
}

pub trait TerminalHost: Send + Sync {
    /// `None`: the run has no live terminal.
    fn attach(
        &self,
        run_id: &str,
        cols: u16,
        rows: u16,
        sink: Box<dyn TerminalSink>,
    ) -> Option<Attached>;
}

#[derive(Debug, Default)]
pub struct NoTerminals;

impl TerminalHost for NoTerminals {
    fn attach(&self, _: &str, _: u16, _: u16, _: Box<dyn TerminalSink>) -> Option<Attached> {
        None
    }
}

/// The `snapshot` terminal frame's payload (packages/protocol/src/wire/terminal.ts
/// `encodeSnapshot`): u32 BE header length, JSON `{cols, rows, seq}`, then the screen bytes.
#[must_use]
pub fn encode_snapshot(data: &str, cols: u16, rows: u16) -> Vec<u8> {
    let header = serde_json::json!({ "cols": cols, "rows": rows, "seq": 0 }).to_string();
    let len = u32::try_from(header.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(4 + header.len() + data.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(data.as_bytes());
    out
}
