//! What can be set about Captain.

use std::path::PathBuf;
use std::time::Duration;

use crate::config::DaemonConfig;

/// Captain's knobs, the TS variables (`CAPTAIN_CHECKPOINT_EVERY_MIN` …).
#[derive(Debug, Clone)]
pub struct CaptainOptions {
    pub home: PathBuf,
    pub workspace: String,
    pub model: String,
    /// Written at shutdown so the next daemon resumes Captain (`captain-resume.json`).
    pub state_file: PathBuf,
    pub checkpoint_every_ms: i64,
    pub checkpoint_at_ctx_pct: f64,
    /// Captain's questions to the person close unanswered after this.
    /// Quiet for this long, a long conversation is replaced (`cooling`).
    pub checkpoint_idle_ms: i64,
    pub checkpoint_idle_ctx_pct: f64,
    pub ask_ttl_ms: i64,
    /// The news that a task is done waits this long for the checks of its PR.
    pub done_wait_ms: i64,
    /// The scheduler starts approved trees' leaders and workers.
    pub scheduler_on: bool,
    pub auto_verify: bool,
    pub tick: Duration,
    /// Captain runs as interactive Claude in a pty from the start (V2-RUST §5): messages reach
    /// its terminal through the inbox, rotation is `/exit` + a primed fresh session. Off: the TS
    /// behaviour, a headless dock run with a terminal switch. `CAPTAIN_CAPTAIN_TERMINAL`, on
    /// unless `=0` (off in test mode unless `=1`, so the dock cases keep their spec).
    pub terminal_default: bool,
}

impl CaptainOptions {
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn from_config(cfg: &DaemonConfig) -> Self {
        let tick = cfg
            .test_ms("CAPTAIN_TEST_CAPTAIN_TICK_MS")
            .unwrap_or(60_000)
            .max(1);
        Self {
            home: cfg.home.clone(),
            workspace: crate::domains::workspace_config::workspace(cfg)
                .display()
                .to_string(),
            model: cfg.captain_model.clone(),
            state_file: cfg.home.join("captain-resume.json"),
            checkpoint_every_ms: (cfg.seconds("CAPTAIN_CHECKPOINT_EVERY_MIN", 120.0) * 60_000.0)
                as i64,
            // Every step reads the whole conversation again: at 70 that was 73% of what the chat
            // cost in a busy half hour (12/24).
            checkpoint_at_ctx_pct: cfg
                .seconds("CAPTAIN_CHECKPOINT_AT_CTX_PCT", 40.0)
                .min(100.0),
            checkpoint_idle_ms: (cfg.seconds("CAPTAIN_CHECKPOINT_IDLE_MIN", 50.0) * 60_000.0)
                as i64,
            // The replacement costs about $0.36, for nothing when the person is back within the hour.
            // At 22% it saved $0.32, or less than half of that when they come the next day (12/24).
            checkpoint_idle_ctx_pct: cfg.seconds("CAPTAIN_CHECKPOINT_IDLE_CTX_PCT", 25.0),
            ask_ttl_ms: (cfg.seconds("CAPTAIN_ASK_TTL_H", 72.0) * 3_600_000.0) as i64,
            done_wait_ms: (cfg.seconds("CAPTAIN_DONE_WAIT_S", 600.0) * 1000.0) as i64,
            scheduler_on: cfg.flag("CAPTAIN_SCHEDULER"),
            auto_verify: cfg.flag("CAPTAIN_AUTO_VERIFY"),
            tick: Duration::from_millis(tick),
            terminal_default: cfg.flag("CAPTAIN_CAPTAIN_TERMINAL"),
        }
    }
}
