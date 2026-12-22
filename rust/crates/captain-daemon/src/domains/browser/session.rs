//! One task tree's Chrome (§20.2): its CDP connection, its tabs, who drives it, and the guard that
//! sees every request before Chrome sends it.
//!
//! Every target (tab, popup, out-of-process iframe, worker) is attached paused, gets request
//! interception, and only then runs: nothing loads before the guard is in place.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use captain_protocol::{CaptainError, ErrorCode};
use rand::RngCore;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};

use super::cdp::{Cdp, CdpEvent};
use super::chrome::{self, Chrome};
use super::guards;
use super::snapshot;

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
    refs: HashMap<u32, i64>,
    console: VecDeque<ConsoleEntry>,
    console_seq: u64,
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

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.cdp.is_closed()
    }

    pub async fn stop(&self) {
        let child = self.chrome.lock().await.take();
        if let Some(mut c) = child {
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
                let _ = c.kill().await;
            }
        }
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
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let notified = self.changed.notified();
            {
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.target_id == target) {
                    t.run_id.clone_from(&run_id);
                    let out = info(t);
                    s.claims.remove(&target);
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
                self.lock().claims.remove(&target);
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

    async fn eval(&self, session: &str, expr: &str) -> Result<Value, CaptainError> {
        let r = self
            .cdp
            .call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
                Some(session),
            )
            .await?;
        Ok(r.get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Wait until the document is loaded (or the wait runs out: a slow page still answers).
    async fn settle(&self, session: &str, first: Duration) {
        tokio::time::sleep(first).await;
        let deadline = Instant::now() + LOAD_WAIT;
        while Instant::now() < deadline {
            match self.eval(session, "document.readyState").await {
                Ok(Value::String(s)) if s == "complete" => return,
                Err(_) => return,
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    /// Current URL and title, straight from Chrome.
    pub async fn where_is(&self, id: &str) -> Result<(String, String), CaptainError> {
        let (_, target) = self.tab_session(id)?;
        let r = self
            .cdp
            .call("Target.getTargetInfo", json!({ "targetId": target }), None)
            .await?;
        let ti = r.get("targetInfo").cloned().unwrap_or(Value::Null);
        let url = ti
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let title = ti
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.url.clone_from(&url);
            t.title.clone_from(&title);
        }
        Ok((url, title))
    }

    pub async fn navigate(&self, id: &str, url: &str) -> Result<(String, String), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let r = self
            .cdp
            .call("Page.navigate", json!({ "url": url }), Some(&session))
            .await?;
        if let Some(e) = r.get("errorText").and_then(Value::as_str) {
            return Err(blocked_or(e, url));
        }
        self.settle(&session, Duration::from_millis(50)).await;
        self.where_is(id).await
    }

    pub async fn back(
        &self,
        id: &str,
        check: impl Fn(&str) -> Result<(), CaptainError>,
    ) -> Result<(String, String), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let h = self
            .cdp
            .call("Page.getNavigationHistory", json!({}), Some(&session))
            .await?;
        let idx = h.get("currentIndex").and_then(Value::as_i64).unwrap_or(0);
        let entries = h
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(prev) = usize::try_from(idx - 1).ok().and_then(|i| entries.get(i)) else {
            return Err(err(ErrorCode::Conflict, "nothing to go back to"));
        };
        check(prev.get("url").and_then(Value::as_str).unwrap_or(""))?;
        let entry = prev.get("id").cloned().unwrap_or(Value::Null);
        self.cdp
            .call(
                "Page.navigateToHistoryEntry",
                json!({ "entryId": entry }),
                Some(&session),
            )
            .await?;
        self.settle(&session, Duration::from_millis(100)).await;
        self.where_is(id).await
    }

    pub async fn reload(&self, id: &str) -> Result<(String, String), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        self.cdp
            .call("Page.reload", json!({}), Some(&session))
            .await?;
        self.settle(&session, Duration::from_millis(100)).await;
        self.where_is(id).await
    }

    pub async fn snapshot(&self, id: &str) -> Result<(String, usize), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let r = self
            .cdp
            .call("Accessibility.getFullAXTree", json!({}), Some(&session))
            .await?;
        let nodes = r
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let snap = snapshot::render(&nodes);
        let n = snap.refs.len();
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.refs = snap.refs;
        }
        Ok((snap.text, n))
    }

    fn backend_of(&self, id: &str, r: &str) -> Result<(String, i64), CaptainError> {
        let s = self.lock();
        let t = s
            .tabs
            .get(id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {id}")))?;
        let n: u32 = r.trim_start_matches('e').parse().unwrap_or(0);
        let node = t.refs.get(&n).copied().ok_or_else(|| {
            err(
                ErrorCode::NotFound,
                format!("no ref {r} in {id}'s latest snapshot"),
            )
            .with_hint("refs change when the page does: run capi browser snapshot again")
        })?;
        Ok((t.session.clone(), node))
    }

    pub async fn click(&self, id: &str, r: &str) -> Result<(), CaptainError> {
        let (session, node) = self.backend_of(id, r)?;
        let _ = self
            .cdp
            .call(
                "DOM.scrollIntoViewIfNeeded",
                json!({ "backendNodeId": node }),
                Some(&session),
            )
            .await;
        let q = self
            .cdp
            .call(
                "DOM.getContentQuads",
                json!({ "backendNodeId": node }),
                Some(&session),
            )
            .await
            .map_err(|_| stale(r))?;
        let quad: Vec<f64> = q
            .get("quads")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        if quad.len() < 8 {
            return Err(err(
                ErrorCode::Conflict,
                format!("{r} is not visible on the page"),
            ));
        }
        let x = (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0;
        let y = (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0;
        for (t, btn) in [
            ("mouseMoved", "none"),
            ("mousePressed", "left"),
            ("mouseReleased", "left"),
        ] {
            self.cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({ "type": t, "x": x, "y": y, "button": btn, "clickCount": i32::from(t != "mouseMoved") }),
                    Some(&session),
                )
                .await?;
        }
        self.settle(&session, Duration::from_millis(300)).await;
        Ok(())
    }

    pub async fn type_text(
        &self,
        id: &str,
        r: &str,
        text: &str,
        submit: bool,
    ) -> Result<(), CaptainError> {
        let (session, node) = self.backend_of(id, r)?;
        let obj = self
            .cdp
            .call(
                "DOM.resolveNode",
                json!({ "backendNodeId": node }),
                Some(&session),
            )
            .await
            .map_err(|_| stale(r))?;
        let object_id = obj
            .get("object")
            .and_then(|o| o.get("objectId"))
            .cloned()
            .ok_or_else(|| stale(r))?;
        // Focus and select what is there, so typing replaces it.
        self.cdp
            .call(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object_id,
                    "functionDeclaration": "function(){this.scrollIntoView({block:'center'});this.focus();if(typeof this.select==='function'){this.select();}else{const r=document.createRange();r.selectNodeContents(this);const s=getSelection();s.removeAllRanges();s.addRange(r);}}",
                }),
                Some(&session),
            )
            .await?;
        if text.is_empty() {
            self.key(&session, "Backspace").await?;
        } else {
            self.cdp
                .call("Input.insertText", json!({ "text": text }), Some(&session))
                .await?;
        }
        if submit {
            self.key(&session, "Enter").await?;
            self.settle(&session, Duration::from_millis(300)).await;
        }
        Ok(())
    }

    async fn key(&self, session: &str, key: &str) -> Result<(), CaptainError> {
        let (code, vk, text) = special_key(key).unwrap_or((key, 0, ""));
        let mut down = json!({ "type": if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "key": key, "code": code, "windowsVirtualKeyCode": vk });
        if !text.is_empty() {
            down["text"] = json!(text);
        }
        self.cdp
            .call("Input.dispatchKeyEvent", down, Some(session))
            .await?;
        self.cdp
            .call(
                "Input.dispatchKeyEvent",
                json!({ "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk }),
                Some(session),
            )
            .await?;
        Ok(())
    }

    pub async fn screenshot(&self, id: &str, full_page: bool) -> Result<Vec<u8>, CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let r = self
            .cdp
            .call(
                "Page.captureScreenshot",
                json!({ "format": "png", "captureBeyondViewport": full_page }),
                Some(&session),
            )
            .await?;
        let data = r.get("data").and_then(Value::as_str).unwrap_or("");
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| err(ErrorCode::Internal, format!("screenshot: {e}")))
    }

    #[must_use]
    pub fn console(&self, id: &str, since: u64) -> Option<(Vec<ConsoleEntry>, u64)> {
        let s = self.lock();
        let t = s.tabs.get(id)?;
        let items: Vec<ConsoleEntry> = t
            .console
            .iter()
            .filter(|e| e.seq > since)
            .cloned()
            .collect();
        Some((items, t.console_seq))
    }

    /// The newest frame after `after`, waiting up to `wait` for one; starts the screencast.
    pub async fn frame(
        &self,
        id: &str,
        after: u64,
        wait: Duration,
    ) -> Result<Option<Frame>, CaptainError> {
        let (session, start) = {
            let mut s = self.lock();
            let t = s
                .tabs
                .get_mut(id)
                .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {id}")))?;
            t.viewed_at = Instant::now();
            let start = !t.screencast;
            t.screencast = true;
            (t.session.clone(), start)
        };
        if start {
            self.cdp
                .call(
                    "Page.startScreencast",
                    json!({ "format": "jpeg", "quality": 70, "maxWidth": 1600, "maxHeight": 1200, "everyNthFrame": 1 }),
                    Some(&session),
                )
                .await?;
        }
        let deadline = Instant::now() + wait;
        loop {
            let notified = self.changed.notified();
            {
                let s = self.lock();
                let Some(t) = s.tabs.get(id) else {
                    return Err(err(ErrorCode::NotFound, format!("no browser tab {id}")));
                };
                if let Some(f) = &t.frame
                    && f.seq > after
                {
                    return Ok(Some(f.clone()));
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return Ok(None);
            }
        }
    }

    /// Stop screencasts nobody has looked at for `after`.
    pub fn stop_unwatched(&self, after: Duration) {
        let mut s = self.lock();
        for t in s.tabs.values_mut() {
            if t.screencast && t.viewed_at.elapsed() > after {
                t.screencast = false;
                // The next viewer waits for a fresh frame rather than one from before.
                if let Some(f) = t.frame.take() {
                    t.frame_seq = f.seq;
                }
                self.cdp
                    .send("Page.stopScreencast", json!({}), Some(&t.session));
            }
        }
    }

    /// One input event from the person's panel.
    pub async fn input(&self, id: &str, ev: &Value) -> Result<(), CaptainError> {
        let (session, _) = self.tab_session(id)?;
        let kind = ev.get("kind").and_then(Value::as_str).unwrap_or("");
        let f = |k: &str| ev.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        match kind {
            "mouse" => {
                let mut p = json!({
                    "type": ev.get("type").and_then(Value::as_str).unwrap_or("mouseMoved"),
                    "x": f("x"), "y": f("y"),
                    "button": ev.get("button").and_then(Value::as_str).unwrap_or("none"),
                });
                if let Some(c) = ev.get("clickCount") {
                    p["clickCount"] = c.clone();
                }
                self.cdp
                    .call("Input.dispatchMouseEvent", p, Some(&session))
                    .await?;
            }
            "wheel" => {
                self.cdp
                    .call(
                        "Input.dispatchMouseEvent",
                        json!({ "type": "mouseWheel", "x": f("x"), "y": f("y"), "deltaX": f("deltaX"), "deltaY": f("deltaY") }),
                        Some(&session),
                    )
                    .await?;
            }
            "key" => {
                let key = ev.get("key").and_then(Value::as_str).unwrap_or("");
                let ty = ev.get("type").and_then(Value::as_str).unwrap_or("keyDown");
                let (code, vk, text) = special_key(key).unwrap_or((key, 0, ""));
                let code = ev.get("code").and_then(Value::as_str).unwrap_or(code);
                let mut p = json!({ "key": key, "code": code, "windowsVirtualKeyCode": vk,
                    "modifiers": ev.get("modifiers").cloned().unwrap_or(json!(0)) });
                p["type"] = json!(match (ty, text.is_empty()) {
                    ("keyDown", true) => "rawKeyDown",
                    (t, _) => t,
                });
                if ty == "keyDown" && !text.is_empty() {
                    p["text"] = json!(text);
                }
                self.cdp
                    .call("Input.dispatchKeyEvent", p, Some(&session))
                    .await?;
            }
            "text" => {
                let text = ev.get("text").and_then(Value::as_str).unwrap_or("");
                self.cdp
                    .call("Input.insertText", json!({ "text": text }), Some(&session))
                    .await?;
            }
            _ => return Err(err(ErrorCode::Validation, "unknown input event")),
        }
        Ok(())
    }

    /// Decide one paused request: Captain's ports never; a top-level page load while agents drive
    /// only to hosts they may act on.
    fn decide(&self, ev: &CdpEvent) {
        let Some(session) = ev.session.as_deref() else {
            return;
        };
        let p = &ev.params;
        let Some(request_id) = p.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let url = p
            .get("request")
            .and_then(|r| r.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut refusal = guards::check_request(url, &self.ports).err();
        if refusal.is_none() && p.get("resourceType").and_then(Value::as_str) == Some("Document") {
            let s = self.lock();
            let frame = p.get("frameId").and_then(Value::as_str).unwrap_or("");
            let top = s
                .tabs
                .values()
                .any(|t| t.session == session && t.target_id == frame);
            if top && s.control == Control::Agent {
                refusal = guards::check_agent_url(url, &s.allow, &self.ports).err();
            }
        }
        match refusal {
            Some(r) => {
                tracing::info!(root = %self.root, reason = %r.0, "browser request blocked");
                self.cdp.send(
                    "Fetch.failRequest",
                    json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
                    Some(session),
                );
            }
            None => self.cdp.send(
                "Fetch.continueRequest",
                json!({ "requestId": request_id }),
                Some(session),
            ),
        }
    }

    /// Whether an attaching page is Chrome's startup blank arriving after the first `new_tab`
    /// (targets finish attaching in any order). Claims it: the caller closes it instead of adding
    /// a stray "about:blank" tab that the web panel would switch to.
    fn take_late_startup_blank(&self, ti: &Value, target: &str) -> bool {
        let mut st = self.lock();
        let blank = ti.get("url").and_then(Value::as_str).unwrap_or("") == "about:blank";
        let late = !st.fresh && st.startup_blank && blank && !st.claims.contains_key(target);
        if late {
            st.startup_blank = false;
        }
        late
    }

    fn on_attached(self: &Arc<Self>, ev: &CdpEvent) {
        let p = &ev.params;
        let Some(session) = p
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        let ti = p.get("targetInfo").cloned().unwrap_or(Value::Null);
        let kind = ti
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let target = ti
            .get("targetId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let cdp = &me.cdp;
            let s = Some(session.as_str());
            if matches!(
                kind.as_str(),
                "page" | "iframe" | "worker" | "shared_worker" | "service_worker"
            ) && let Err(e) = cdp
                .call(
                    "Fetch.enable",
                    json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
                    s,
                )
                .await
            {
                // A target that cannot be guarded does not run.
                tracing::warn!(kind, error = %e, "browser target without interception: closing it");
                let _ = cdp
                    .call("Target.closeTarget", json!({ "targetId": target }), None)
                    .await;
                return;
            }
            prepare_page(cdp, &kind, me.headed, s).await;
            if kind == "page" {
                let late_startup_blank = me.take_late_startup_blank(&ti, &target);
                if late_startup_blank {
                    let _ = cdp
                        .call("Target.closeTarget", json!({ "targetId": target }), None)
                        .await;
                    return;
                }
                let mut st = me.lock();
                let run_id = st.claims.get(&target).cloned().flatten();
                let id = new_tab_id();
                st.tabs.insert(
                    id.clone(),
                    Tab {
                        id,
                        target_id: target.clone(),
                        session: session.clone(),
                        run_id,
                        url: ti
                            .get("url")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        title: ti
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        opened_at: (me.now_iso)(),
                        refs: HashMap::new(),
                        console: VecDeque::new(),
                        console_seq: 0,
                        frame: None,
                        frame_seq: 0,
                        screencast: false,
                        viewed_at: Instant::now()
                            .checked_sub(Duration::from_secs(3600))
                            .unwrap_or_else(Instant::now),
                    },
                );
                drop(st);
                me.changed.notify_waiters();
            }
            let _ = cdp
                .call("Runtime.runIfWaitingForDebugger", json!({}), s)
                .await;
        });
    }

    fn on_event(self: &Arc<Self>, ev: &CdpEvent) {
        match ev.method.as_str() {
            "Fetch.requestPaused" => self.decide(ev),
            "Target.attachedToTarget" => self.on_attached(ev),
            "Target.detachedFromTarget" => {
                if let Some(sid) = ev.params.get("sessionId").and_then(Value::as_str) {
                    self.lock().tabs.retain(|_, t| t.session != sid);
                    self.changed.notify_waiters();
                }
            }
            "Target.targetDestroyed" => {
                if let Some(tid) = ev.params.get("targetId").and_then(Value::as_str) {
                    self.lock().tabs.retain(|_, t| t.target_id != tid);
                    self.changed.notify_waiters();
                }
            }
            "Target.targetInfoChanged" => {
                let ti = ev.params.get("targetInfo").cloned().unwrap_or(Value::Null);
                let tid = ti.get("targetId").and_then(Value::as_str).unwrap_or("");
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.target_id == tid) {
                    ti.get("url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .clone_into(&mut t.url);
                    ti.get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .clone_into(&mut t.title);
                }
            }
            "Runtime.consoleAPICalled" | "Runtime.exceptionThrown" | "Log.entryAdded" => {
                if let (Some(sid), Some((level, text))) =
                    (ev.session.as_deref(), console_line(&ev.method, &ev.params))
                {
                    let now = (self.now_iso)();
                    let mut s = self.lock();
                    if let Some(t) = s.tabs.values_mut().find(|t| t.session == sid) {
                        t.console_seq += 1;
                        t.console.push_back(ConsoleEntry {
                            seq: t.console_seq,
                            level,
                            text,
                            at: now,
                        });
                        while t.console.len() > CONSOLE_KEEP {
                            t.console.pop_front();
                        }
                    }
                }
            }
            "Page.screencastFrame" => {
                let Some(sid) = ev.session.as_deref() else {
                    return;
                };
                if let Some(n) = ev.params.get("sessionId") {
                    self.cdp.send(
                        "Page.screencastFrameAck",
                        json!({ "sessionId": n }),
                        Some(sid),
                    );
                }
                let data = ev
                    .params
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let meta = ev.params.get("metadata").cloned().unwrap_or(Value::Null);
                let mut s = self.lock();
                if let Some(t) = s.tabs.values_mut().find(|t| t.session == sid) {
                    t.frame_seq += 1;
                    let seq = t.frame_seq;
                    t.frame = Some(Frame {
                        seq,
                        data: Arc::new(data),
                        width: meta
                            .get("deviceWidth")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                        height: meta
                            .get("deviceHeight")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                    });
                }
                drop(s);
                self.changed.notify_waiters();
            }
            _ => {}
        }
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

fn stale(r: &str) -> CaptainError {
    err(ErrorCode::NotFound, format!("{r} is no longer on the page"))
        .with_hint("run capi browser snapshot again for fresh refs")
}

fn blocked_or(error_text: &str, url: &str) -> CaptainError {
    if error_text.contains("BLOCKED_BY_CLIENT") {
        err(
            ErrorCode::Forbidden,
            format!("{url}: blocked by the shared browser's guard"),
        )
    } else {
        err(ErrorCode::Conflict, format!("{url}: {error_text}"))
    }
}

/// `(code, windowsVirtualKeyCode, text)` for keys that are not plain text.
fn special_key(key: &str) -> Option<(&'static str, i32, &'static str)> {
    Some(match key {
        "Enter" => ("Enter", 13, "\r"),
        "Backspace" => ("Backspace", 8, ""),
        "Tab" => ("Tab", 9, ""),
        "Escape" => ("Escape", 27, ""),
        "Delete" => ("Delete", 46, ""),
        "ArrowLeft" => ("ArrowLeft", 37, ""),
        "ArrowUp" => ("ArrowUp", 38, ""),
        "ArrowRight" => ("ArrowRight", 39, ""),
        "ArrowDown" => ("ArrowDown", 40, ""),
        "Home" => ("Home", 36, ""),
        "End" => ("End", 35, ""),
        "PageUp" => ("PageUp", 33, ""),
        "PageDown" => ("PageDown", 34, ""),
        _ => return None,
    })
}

fn console_line(method: &str, p: &Value) -> Option<(String, String)> {
    match method {
        "Runtime.consoleAPICalled" => {
            let level = p
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_owned();
            let text = p
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|a| {
                    a.get("value")
                        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                        .or_else(|| {
                            a.get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" ");
            Some((level, text))
        }
        "Runtime.exceptionThrown" => {
            let d = p.get("exceptionDetails")?;
            let text = d
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| d.get("text").and_then(Value::as_str))
                .unwrap_or("exception")
                .to_owned();
            Some(("error".into(), text))
        }
        "Log.entryAdded" => {
            let e = p.get("entry")?;
            // Console messages arrive twice otherwise (Runtime and Log).
            if e.get("source").and_then(Value::as_str) == Some("console-api") {
                return None;
            }
            let level = e
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned();
            let mut text = e
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if let Some(u) = e.get("url").and_then(Value::as_str) {
                text = format!("{text} ({u})");
            }
            Some((level, text))
        }
        _ => None,
    }
}

/// What a paused page or iframe gets before it runs.
async fn prepare_page(cdp: &Cdp, kind: &str, headed: bool, s: Option<&str>) {
    if !matches!(kind, "page" | "iframe") {
        return;
    }
    let attach = json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true });
    let _ = cdp.call("Target.setAutoAttach", attach, s).await;
    for domain in ["Page.enable", "Runtime.enable", "Log.enable"] {
        let _ = cdp.call(domain, json!({}), s).await;
    }
    if kind == "page" && headed {
        // A tab behind another one, or a window without focus, still draws and takes input at full
        // speed: a click in a background tab took 5 s (Mac mini 12/22).
        let on = json!({ "enabled": true });
        let _ = cdp.call("Emulation.setFocusEmulationEnabled", on, s).await;
    }
}

async fn event_loop(me: std::sync::Weak<Session>, mut rx: broadcast::Receiver<CdpEvent>) {
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!(skipped = n, "browser events lagged");
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        };
        let Some(s) = me.upgrade() else { break };
        if ev.method != "Fetch.requestPaused" {
            tracing::debug!(method = %ev.method, session = ?ev.session, "browser event");
        }
        if ev.method == "Captain.closed" {
            s.changed.notify_waiters();
            break;
        }
        s.on_event(&ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_lines_join_args_and_skip_duplicates() {
        let p = json!({ "type": "warn", "args": [{ "type": "string", "value": "a" }, { "type": "number", "value": 2 }] });
        assert_eq!(
            console_line("Runtime.consoleAPICalled", &p),
            Some(("warn".into(), "a 2".into()))
        );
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
