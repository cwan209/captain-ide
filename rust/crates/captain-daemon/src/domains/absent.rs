//! Cards that come while the desktop app is closed. The app posts its own notifications, so with it
//! closed nobody heard of a card, and a tree of tasks stood still for 41 minutes on two of them
//! (12/23). The daemon then runs the app's program without a window (`--notify <ask>…`): it has the
//! person's language and the cards' words, and macOS shows the notification under its name.
//!
//! Cards that come close together make one notification, and the next one comes [`PAUSE_S`] later
//! at the earliest. `"notifications": { "whenClosed": false }` in `config.json` turns it off.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::AskState;
use captain_core::domains::asks::AskListParams;
use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::workspace_config;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::events::Committed;
use crate::files::write_private_json;
use crate::runtime::Runtime;
use crate::store::Store;

/// From the first card to the notification: more often follow, and some are settled by themselves.
const GATHER_S: f64 = 20.0;
const PAUSE_S: f64 = 300.0;
/// A plan's card is not up before its check is through: the app is asked again after this long.
const AGAIN_S: f64 = 60.0;
const ANSWERS_WITHIN: Duration = Duration::from_secs(60);

/// The desktop apps connected now.
#[derive(Debug, Default, Clone)]
pub struct Apps(Arc<AtomicUsize>);

/// One connected app, until dropped.
#[derive(Debug)]
pub struct AppHere(Arc<AtomicUsize>);

impl Apps {
    #[must_use]
    pub fn enter(&self) -> AppHere {
        self.0.fetch_add(1, Ordering::SeqCst);
        AppHere(Arc::clone(&self.0))
    }

    #[must_use]
    pub fn any(&self) -> bool {
        self.0.load(Ordering::SeqCst) > 0
    }
}

impl Drop for AppHere {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub struct AbsentNotices {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    sub: Mutex<Option<Subscription>>,
}

impl AbsentNotices {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            sub: Mutex::default(),
        })
    }

    fn wait(&self, name: &str, fallback: f64) -> Duration {
        Duration::from_secs_f64(self.rt.config.seconds(name, fallback))
    }

    async fn run(self: Arc<Self>, mut cards: mpsc::UnboundedReceiver<String>) {
        let gather = self.wait("CAPTAIN_NOTIFY_GATHER_S", GATHER_S);
        let pause = self.wait("CAPTAIN_NOTIFY_PAUSE_S", PAUSE_S);
        let again = self.wait("CAPTAIN_NOTIFY_AGAIN_S", AGAIN_S);
        let mut waiting = self.left_over();
        let mut quiet_until = Instant::now();
        let mut due = (!waiting.is_empty()).then(|| Instant::now() + gather);
        let mut kept = BTreeSet::new();
        loop {
            if waiting != kept {
                self.keep(&waiting);
                kept.clone_from(&waiting);
            }
            let at = due.unwrap_or_else(Instant::now);
            tokio::select! {
                () = self.rt.shutdown.cancelled() => return,
                card = cards.recv() => {
                    let Some(card) = card else { return };
                    waiting.insert(card);
                    due.get_or_insert_with(|| (Instant::now() + gather).max(quiet_until));
                }
                () = tokio::time::sleep_until(at), if due.is_some() => {
                    due = None;
                    if self.tell(&mut waiting).await {
                        quiet_until = Instant::now() + pause;
                    }
                    if !waiting.is_empty() {
                        due = Some((Instant::now() + again).max(quiet_until));
                    }
                }
            }
        }
    }

    fn file(&self) -> PathBuf {
        self.rt.config.home.join("untold-cards.json")
    }

    fn keep(&self, waiting: &BTreeSet<String>) {
        if let Err(e) = write_private_json(&self.file(), waiting) {
            tracing::warn!(error = %e, "could not keep which cards the person has not heard of");
        }
    }

    /// Cards the last daemon ended with before it told of them, and those that came while this one
    /// started: nobody was told of either (exploratory test 12/23).
    fn left_over(&self) -> BTreeSet<String> {
        let raw = std::fs::read(self.file()).unwrap_or_default();
        let mut cards: BTreeSet<String> = serde_json::from_slice(&raw).unwrap_or_default();
        let open = AskListParams {
            state: Some(AskState::Open),
            route_to: Some("user".to_owned()),
            ..AskListParams::default()
        };
        match self.store.query(|c| c.ask_list(&open)) {
            Ok(page) => {
                let new = page
                    .items
                    .into_iter()
                    .filter(|a| a.created_at >= self.rt.started_at);
                cards.extend(new.map(|a| a.id));
            }
            Err(e) => tracing::warn!(error = %e, "could not look for cards that wait"),
        }
        cards
    }

    /// Tells the person of what still waits. Whether a notification went out; what is left in
    /// `waiting` has to be tried again.
    async fn tell(&self, waiting: &mut BTreeSet<String>) -> bool {
        waiting.retain(|id| self.is_open(id));
        let program = self.program();
        if waiting.is_empty() || self.rt.apps.any() || !self.wanted() || program.is_none() {
            waiting.clear();
            return false;
        }
        let told = match self.show(&program.unwrap_or_default(), waiting).await {
            Ok(told) => told,
            Err(why) => {
                tracing::warn!(why, "could not notify the person of a card");
                waiting.clear();
                return false;
            }
        };
        let before = waiting.len();
        waiting.retain(|id| !told.lines().any(|t| t.trim() == id));
        waiting.len() < before
    }

    fn is_open(&self, id: &str) -> bool {
        self.store
            .query(|c| c.ask_get(id))
            .is_ok_and(|a| a.ask.state == AskState::Open && a.ask.route_to == "user")
    }

    /// A section that cannot be read was most likely written to turn this off.
    fn wanted(&self) -> bool {
        let cfg = workspace_config::load(&self.rt.config.home);
        cfg.usable("notifications").is_ok() && cfg.notifications.when_closed.unwrap_or(true)
    }

    /// The app that was last opened on this home, as it wrote down itself. None was: a daemon used
    /// only through `capi`, or a test's.
    fn program(&self) -> Option<PathBuf> {
        #[derive(Deserialize)]
        struct Saved {
            program: PathBuf,
        }
        let raw = std::fs::read(self.rt.config.home.join("desktop-app.json")).ok()?;
        let saved: Saved = serde_json::from_slice(&raw).ok()?;
        (saved.program.is_absolute() && saved.program.is_file()).then_some(saved.program)
    }

    /// Runs the app for these cards; it prints the ones it told of.
    async fn show(&self, program: &Path, cards: &BTreeSet<String>) -> Result<String, String> {
        let app = Command::new(program)
            .arg("--notify")
            .args(cards)
            .env("CAPTAIN_HOME", &self.rt.config.home)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(ANSWERS_WITHIN, app)
            .await
            .map_err(|_| "the app did not finish in time".to_owned())?
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{}: {}", out.status, said.trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// The asks of a batch that now wait for the person: new, or handed on by their leader.
fn for_the_person(batch: &Committed) -> Vec<String> {
    let to_person = |e: &Value| {
        let route = match e.get("type").and_then(Value::as_str) {
            Some("ask.created") => "/payload/ask/routeTo",
            // Only what changed is in `after`.
            Some("ask.routed") => "/payload/after/routeTo",
            _ => return false,
        };
        e.pointer(route).and_then(Value::as_str) == Some("user")
    };
    let new = batch.0.iter().filter(|e| to_person(&e.json));
    new.map(|e| e.entity_id.clone()).collect()
}

impl Domain for AbsentNotices {
    fn name(&self) -> &'static str {
        "absent-notices"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let apps = self.rt.apps.clone();
        let sub = self.rt.bus.on(move |b: &Committed| {
            for id in for_the_person(b) {
                // An open app tells the person itself.
                if !apps.any() {
                    let _ = tx.send(id);
                }
            }
        });
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        tokio::spawn(self.run(rx));
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "absent_tests.rs"]
mod tests;
