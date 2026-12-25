//! One task tree's Chrome (§20.2): its CDP connection, its tabs, who drives it, and the guard that
//! sees every request before Chrome sends it.
//!
//! Every target (tab, popup, out-of-process iframe, worker) is attached paused, gets request
//! interception, and only then runs: nothing loads before the guard is in place.

mod beside;
mod clickable;
mod crash;
mod dialogs;
mod element;
mod events;
mod files;
mod frames;
mod look;
mod outside;
mod page;

pub use dialogs::{Accept, Answered};
use events::event_loop;
pub use look::View;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use captain_protocol::{CaptainError, ErrorCode};
use rand::RngCore;
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::cdp::Cdp;
use super::chrome::{self, Chrome};
use super::guards;
use super::snapshot;
use crate::own_lock::{self, OwnGuard};

const CONSOLE_KEEP: usize = 500;
/// How long a navigation may take before the call answers anyway (the page may still load).
const LOAD_WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Agent,
    User,
}

impl Control {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::User => "user",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConsoleEntry {
    pub seq: u64,
    pub level: String,
    pub text: String,
    pub at: String,
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub seq: u64,
    pub data: Arc<String>,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug)]
pub struct Tab {
    pub id: String,
    pub target_id: String,
    pub session: String,
    pub run_id: Option<String>,
    pub url: String,
    pub title: String,
    pub opened_at: String,
    /// Its page crashed and no other has been asked for since (`session/crash.rs`).
    crashed: bool,
    refs: HashMap<u32, i64>,
    named: Vec<snapshot::Named>,
    /// Requests under way, while someone waits for the page to be quiet (`session/look.rs`).
    loading: HashSet<String>,
    console: VecDeque<ConsoleEntry>,
    console_seq: u64,
    /// The last line from before the page that is there now.
    console_before: u64,
    /// The alert, confirm or prompt the page waits in (`session/dialogs.rs`).
    dialog: Option<dialogs::Dialog>,
    /// The click that is on its way may have a question of the page answered with OK.
    accept: Option<dialogs::Accept>,
    /// The last question of the page and whether Captain said OK, since that click.
    answered: Option<Answered>,
    chooser: Option<files::Chooser>,
    /// The scheme of a link to another program that the page tried to follow.
    outside: Option<String>,
    frame: Option<Frame>,
    /// Last frame number handed out; keeps counting across screencast restarts.
    frame_seq: u64,
    screencast: bool,
    viewed_at: Instant,
}

/// What the domain shows of a tab.
#[derive(Debug, Clone)]
pub struct TabInfo {
    pub id: String,
    pub run_id: Option<String>,
    pub url: String,
    pub title: String,
    pub opened_at: String,
}

#[derive(Debug)]
struct State {
    tabs: BTreeMap<String, Tab>,
    control: Control,
    allow: Vec<String>,
    last_used: Instant,
    agent_acted: Option<Instant>,
    /// Target ids `open` waits for, with the run that asked.
    claims: HashMap<String, Option<String>>,
    /// Until the first `new_tab`: the blank tab Chrome starts with is closed then.
    fresh: bool,
    /// Chrome's startup blank has not been closed yet. Targets finish attaching in any order, so it
    /// can land after the first `new_tab` returned; it is closed on arrival then, or it stayed as a
    /// stray "about:blank" tab that the web panel switched to.
    startup_blank: bool,
}

pub struct Session {
    pub root: String,
    pub headed: bool,
    pub profile_dir: PathBuf,
    cdp: Arc<Cdp>,
    chrome: tokio::sync::Mutex<Option<tokio::process::Child>>,
    state: Mutex<State>,
    ports: Vec<u16>,
    /// Held while a tab is in front for its picture.
    front: tokio::sync::Mutex<()>,
    changed: Notify,
    now_iso: Arc<dyn Fn() -> String + Send + Sync>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("headed", &self.headed)
            .finish_non_exhaustive()
    }
}

fn err(code: ErrorCode, msg: impl Into<String>) -> CaptainError {
    CaptainError::new(code, msg)
}

/// Chrome with its helpers, which outlive it when it is killed alone (seen on the Mac mini, 12/25).
async fn kill_group(chrome: &mut tokio::process::Child) {
    if let Some(pid) = chrome.id().and_then(|p| i32::try_from(p).ok()) {
        let group = nix::unistd::Pid::from_raw(pid);
        let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
    }
    let _ = chrome.kill().await;
}

fn new_tab_id() -> String {
    let mut b = [0u8; 4];
    rand::rng().fill_bytes(&mut b);
    format!("b_{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

/// Where a session keeps its files.
#[derive(Debug, Clone)]
pub struct SessionDirs {
    /// Chrome's user data dir (logins live here).
    pub chrome: PathBuf,
    pub downloads: PathBuf,
    pub log: PathBuf,
}

impl SessionDirs {
    #[must_use]
    pub fn of(profiles_dir: &Path, root: &str) -> Self {
        let base = profiles_dir.join(root);
        Self {
            chrome: base.join("chrome"),
            downloads: base.join("downloads"),
            log: base.join("chrome.log"),
        }
    }
}

#[allow(missing_debug_implementations)]
pub struct StartSpec<'a> {
    pub host_rules: Option<&'a str>,
    pub root: &'a str,
    pub exe: &'a Path,
    pub dirs: &'a SessionDirs,
    pub headed: bool,
    pub allow: Vec<String>,
    pub ports: Vec<u16>,
    pub now_iso: Arc<dyn Fn() -> String + Send + Sync>,
}

impl Session {
    pub async fn start(spec: StartSpec<'_>) -> Result<Arc<Self>, CaptainError> {
        let Chrome { child, cdp, .. } = chrome::launch(&chrome::Launch {
            exe: spec.exe,
            profile: &spec.dirs.chrome,
            downloads: &spec.dirs.downloads,
            headed: spec.headed,
            log: &spec.dirs.log,
            host_rules: spec.host_rules,
        })?;
        let me = Arc::new(Self {
            root: spec.root.to_owned(),
            headed: spec.headed,
            profile_dir: spec.dirs.chrome.clone(),
            cdp: Arc::clone(&cdp),
            chrome: tokio::sync::Mutex::new(Some(child)),
            state: Mutex::new(State {
                tabs: BTreeMap::new(),
                control: Control::Agent,
                allow: spec.allow,
                last_used: Instant::now(),
                agent_acted: None,
                claims: HashMap::new(),
                // With a window, Chrome starts without any tab (`--no-startup-window`).
                fresh: !spec.headed,
                startup_blank: !spec.headed,
            }),
            ports: spec.ports,
            front: tokio::sync::Mutex::new(()),
            changed: Notify::new(),
            now_iso: spec.now_iso,
        });
        tokio::spawn(event_loop(Arc::downgrade(&me), cdp.subscribe()));
        let setup = async {
            cdp.call("Browser.getVersion", json!({}), None).await?;
            cdp.call(
                "Target.setDiscoverTargets",
                json!({ "discover": true }),
                None,
            )
            .await?;
            cdp.call(
                "Browser.setDownloadBehavior",
                json!({ "behavior": "allow", "downloadPath": spec.dirs.downloads.display().to_string() }),
                None,
            )
            .await?;
            cdp.call(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
                None,
            )
            .await
        };
        if let Err(e) = tokio::time::timeout(Duration::from_secs(20), setup)
            .await
            .unwrap_or_else(|_| {
                Err(err(
                    ErrorCode::Internal,
                    "the browser did not answer within 20 s",
                ))
            })
        {
            me.stop().await;
            let log = std::fs::read_to_string(&spec.dirs.log).unwrap_or_default();
            let tail: String = log.lines().rev().take(5).collect::<Vec<_>>().join(" | ");
            return Err(err(
                ErrorCode::Internal,
                format!("starting the browser: {e} ({tail})"),
            ));
        }
        Ok(me)
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.cdp.is_closed()
    }

    fn uploads(&self) -> PathBuf {
        self.profile_dir.with_file_name("uploads")
    }

    /// A new place for copies of files a page gets. Chrome reads them when the page does, so they
    /// stay until it stops.
    #[must_use]
    pub fn uploads_dir(&self) -> PathBuf {
        self.uploads().join(new_tab_id())
    }

    pub async fn stop(&self) {
        // Left by a Chrome that ended by itself as well.
        let _ = std::fs::remove_dir_all(self.uploads());
        let child = self.chrome.lock().await.take();
        if let Some(mut c) = child {
            if !self.is_alive() {
                kill_group(&mut c).await;
                return;
            }
            // Browser.close lets Chrome flush the profile (cookies) before it goes.
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.cdp.call("Browser.close", json!({}), None),
            )
            .await;
            if tokio::time::timeout(Duration::from_secs(5), c.wait())
                .await
                .is_err()
            {
                kill_group(&mut c).await;
            }
        }
    }

    pub fn give_up(&self) {
        self.cdp.give_up();
    }

    pub async fn check_pulse(&self) {
        self.cdp.check_pulse().await;
    }

    pub fn touch(&self) {
        self.lock().last_used = Instant::now();
    }

    #[must_use]
    pub fn idle_for(&self) -> Duration {
        let s = self.lock();
        let viewed = s.tabs.values().map(|t| t.viewed_at).max();
        let last = viewed.map_or(s.last_used, |v| v.max(s.last_used));
        last.elapsed()
    }

    #[must_use]
    pub fn control(&self) -> Control {
        self.lock().control
    }

    /// Returns whether it changed.
    pub fn set_control(&self, c: Control) -> bool {
        let mut s = self.lock();
        let changed = s.control != c;
        s.control = c;
        changed
    }

    #[must_use]
    pub fn allow_hosts(&self) -> Vec<String> {
        self.lock().allow.clone()
    }

    pub fn set_allow_hosts(&self, hosts: Vec<String>) {
        self.lock().allow = hosts;
    }

    #[must_use]
    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    #[must_use]
    pub fn agent_acting(&self) -> bool {
        self.lock()
            .agent_acted
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    pub fn mark_agent_action(&self) {
        self.lock().agent_acted = Some(Instant::now());
    }

    #[must_use]
    pub fn tabs(&self) -> Vec<TabInfo> {
        let mut v: Vec<TabInfo> = self.lock().tabs.values().map(info).collect();
        v.sort_by(|a, b| a.opened_at.cmp(&b.opened_at).then_with(|| a.id.cmp(&b.id)));
        v
    }

    pub fn tab(&self, id: &str) -> Result<TabInfo, CaptainError> {
        self.lock()
            .tabs
            .get(id)
            .map(info)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {id}")))
    }

    fn tab_session(&self, id: &str) -> Result<(String, String), CaptainError> {
        let s = self.lock();
        let t = s
            .tabs
            .get(id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {id}")))?;
        Ok((t.session.clone(), t.target_id.clone()))
    }

    #[must_use]
    pub fn has_tab(&self, id: &str) -> bool {
        self.lock().tabs.contains_key(id)
    }

    /// A new tab on about:blank; the caller navigates it. With `front` its window comes forward: only
    /// for the person, since on macOS every page an agent opened took their keyboard focus and kept
    /// it (Mac mini 12/22). An agent's first page still gets a window of its own, so it can be seen.
    pub async fn new_tab(
        &self,
        run_id: Option<String>,
        front: bool,
    ) -> Result<TabInfo, CaptainError> {
        let mut params = json!({ "url": "about:blank" });
        if self.headed {
            params["newWindow"] = json!(self.lock().tabs.is_empty());
            params["background"] = json!(!front);
        }
        let created = self.cdp.call("Target.createTarget", params, None).await?;
        let target = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| err(ErrorCode::Internal, "Target.createTarget gave no targetId"))?
            .to_owned();
        self.lock().claims.insert(target.clone(), run_id.clone());
        let tab = self.attached(&target, run_id).await?;
        // Chrome answers this once the blank page runs. Sent somewhere else before that, one tab in
        // ten crashed on a busy machine.
        let (session, _) = self.tab_session(&tab.id)?;
        let runs = self
            .until_dialog("Runtime.runIfWaitingForDebugger", json!({}), Some(&session))
            .await;
        if let Err(e) = runs {
            let _ = self.close_tab(&tab.id).await;
            return Err(e);
        }
        Ok(tab)
    }

    /// The tab of a page Chrome was asked for, as soon as it is there.
    async fn attached(
        &self,
        target: &str,
        run_id: Option<String>,
    ) -> Result<TabInfo, CaptainError> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let notified = self.changed.notified();
            {
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.target_id == target) {
                    t.run_id.clone_from(&run_id);
                    let out = info(t);
                    s.claims.remove(target);
                    let startup: Vec<String> = if std::mem::take(&mut s.fresh) {
                        s.tabs
                            .values()
                            .filter(|t| {
                                t.target_id != target
                                    && t.url == "about:blank"
                                    && t.run_id.is_none()
                            })
                            .map(|t| t.target_id.clone())
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if !startup.is_empty() {
                        s.startup_blank = false;
                    }
                    drop(s);
                    for t in startup {
                        self.cdp
                            .send("Target.closeTarget", json!({ "targetId": t }), None);
                    }
                    return Ok(out);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                self.lock().claims.remove(target);
                return Err(err(ErrorCode::Internal, "the new tab did not attach"));
            }
        }
    }

    pub async fn close_tab(&self, id: &str) -> Result<bool, CaptainError> {
        let (_, target) = self.tab_session(id)?;
        self.cdp
            .call("Target.closeTarget", json!({ "targetId": target }), None)
            .await?;
        self.lock().tabs.remove(id);
        Ok(true)
    }
}

fn info(t: &Tab) -> TabInfo {
    TabInfo {
        id: t.id.clone(),
        run_id: t.run_id.clone(),
        url: t.url.clone(),
        title: t.title.clone(),
        opened_at: t.opened_at.clone(),
    }
}

fn blocked_or(error_text: &str, url: &str) -> CaptainError {
    if error_text.contains("BLOCKED_BY_CLIENT") {
        err(
            ErrorCode::Forbidden,
            format!("{url}: blocked by the shared browser's guard"),
        )
    } else {
        let e = err(ErrorCode::Conflict, format!("{url}: {error_text}"));
        match error_text {
            // The dev server's own certificate, mostly.
            t if t.contains("ERR_CERT_") => e.with_hint(
                "for your own dev server: goto it in an open tab, then click Advanced and Proceed",
            ),
            t if t.contains("INVALID_AUTH_CREDENTIALS") => {
                e.with_hint("the page wants a name and password: http://name:password@host/")
            }
            t if t.contains("ERR_ABORTED") => {
                e.with_hint("no page came back: a download, or an empty answer")
            }
            _ => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::events::console_line;
    use super::*;

    #[test]
    fn console_lines_join_args_and_skip_duplicates() {
        let p = json!({ "type": "warn", "args": [{ "type": "string", "value": "a" }, { "type": "number", "value": 2 }] });
        assert_eq!(
            console_line("Runtime.consoleAPICalled", &p),
            Some(("warn".into(), "a 2".into()))
        );
        let said = |args: &[&str]| {
            let args: Vec<Value> = args.iter().map(|a| json!({ "value": a })).collect();
            console_line("Runtime.consoleAPICalled", &json!({ "args": args }))
                .unwrap()
                .1
        };
        assert_eq!(
            said(&["%s in %c<App>%c: 5%", "Error", "color: red", "", "more"]),
            "Error in <App>: 5% more"
        );
        assert_eq!(said(&["100%% %s", "a"]), "100% a");
        assert_eq!(said(&["only %s"]), "only %s");
        assert_eq!(said(&["a", "%s", "b"]), "a %s b");
        let dup = json!({ "entry": { "source": "console-api", "level": "info", "text": "x" } });
        assert_eq!(console_line("Log.entryAdded", &dup), None);
        let net = json!({ "entry": { "source": "network", "level": "error", "text": "404", "url": "http://x/y" } });
        assert_eq!(
            console_line("Log.entryAdded", &net),
            Some(("error".into(), "404 (http://x/y)".into()))
        );
    }

    #[test]
    fn tab_ids_look_like_the_protocol_says() {
        let re = regex::Regex::new("^b_[0-9a-f]{8}$").unwrap();
        assert!(re.is_match(&new_tab_id()));
    }
}
