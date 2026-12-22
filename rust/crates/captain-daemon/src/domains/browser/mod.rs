//! The shared browser (TECH_DESIGN §20): one Chrome per task tree, driven over CDP, that agents use
//! with `capi browser …` and the person watches and takes over in the web version.
//!
//! - `chrome.rs` finds and starts Chrome (the only place that does), `cdp.rs` speaks CDP over a
//!   pipe, `session.rs` is one tree's browser, `guards.rs` decides where it may go, `snapshot.rs`
//!   turns the accessibility tree into text with refs.
//! - Tabs are not stored: they live as long as their Chrome. A tree's allowed hosts are kept in
//!   `<home>/browser/profiles/<root>/captain.json`, next to its Chrome profile, and go with it when
//!   the task is deleted.
//! - Agents act only within their own tree, only while the person has not taken it over, and only
//!   on loopback hosts and the tree's allowed hosts. Captain's own ports are blocked for every
//!   request, whoever drives.

pub mod cdp;
pub mod chrome;
pub mod guards;
pub mod host_ask;
pub mod session;
pub mod snapshot;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::BrowserRecordParams;
use captain_core::domains::tasks::LogParams;
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::session::{Control, Session, SessionDirs, StartSpec, TabInfo};
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::events::Committed;
use crate::runtime::Runtime;
use crate::store::Store;

/// `browser` in `~/.captain/config.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserConfig {
    /// A visible Chrome window instead of a headless one. On by default since the desktop app
    /// (Luke 12/20: "打开浏览器" means a real Chrome window); `false` keeps it in the background.
    #[serde(default = "headed_default")]
    pub headed: bool,
    /// The Chrome to start; found in the usual places when absent.
    pub chrome: Option<String>,
    /// Chromes running at once (default 3): each costs a few hundred MB.
    pub max_running: Option<usize>,
    /// Close a tree's Chrome after this many idle minutes (default 10).
    pub idle_minutes: Option<f64>,
}

/// How long a Chrome without tabs keeps its place when another tree needs one.
const SPARE_AFTER: Duration = Duration::from_secs(15);

const fn headed_default() -> bool {
    true
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            headed: headed_default(),
            chrome: None,
            max_running: None,
            idle_minutes: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BrowserOptions {
    pub home: PathBuf,
    pub profiles_dir: PathBuf,
    pub artifacts_dir: PathBuf,
    pub worktrees_dir: PathBuf,
    /// Overrides config.json (tests): `CAPTAIN_CHROME`, `CAPTAIN_BROWSER_HEADED`.
    pub chrome_env: Option<String>,
    pub headed_env: Option<bool>,
    pub idle: Option<Duration>,
    pub tick: Duration,
    pub path_var: Option<String>,
    pub user_home: Option<PathBuf>,
    /// Test builds: `CAPTAIN_TEST_BROWSER_HOST_RULES` → Chrome's `--host-resolver-rules`.
    pub host_rules: Option<String>,
}

impl BrowserOptions {
    #[must_use]
    pub fn from_config(cfg: &crate::config::DaemonConfig) -> Self {
        let home = cfg.home.clone();
        let idle = cfg
            .test_ms("CAPTAIN_TEST_BROWSER_IDLE_MS")
            .map(Duration::from_millis);
        Self {
            profiles_dir: home.join("browser").join("profiles"),
            artifacts_dir: home.join("artifacts").join("browser"),
            worktrees_dir: cfg.worktrees_dir.clone(),
            chrome_env: cfg.var("CAPTAIN_CHROME").map(str::to_owned),
            headed_env: cfg
                .var("CAPTAIN_BROWSER_HEADED")
                .map(|v| v == "1" || v == "true"),
            idle,
            tick: if idle.is_some() {
                Duration::from_millis(200)
            } else {
                Duration::from_secs(5)
            },
            path_var: cfg.var("PATH").map(str::to_owned),
            host_rules: if cfg.test {
                cfg.var("CAPTAIN_TEST_BROWSER_HOST_RULES")
                    .map(str::to_owned)
            } else {
                None
            },
            user_home: cfg.var("HOME").map(PathBuf::from),
            home,
        }
    }

    fn config(&self) -> BrowserConfig {
        let Ok(raw) = std::fs::read_to_string(self.home.join("config.json")) else {
            return BrowserConfig::default();
        };
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&raw) else {
            return BrowserConfig::default();
        };
        match o
            .get("browser")
            .map(|v| serde_json::from_value::<BrowserConfig>(v.clone()))
        {
            Some(Ok(c)) => c,
            Some(Err(e)) => {
                tracing::warn!(error = %e, "config.json: ignoring \"browser\"");
                BrowserConfig::default()
            }
            None => BrowserConfig::default(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TreeFile {
    #[serde(default)]
    allow_hosts: Vec<String>,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> CaptainError {
    CaptainError::new(code, msg)
}

/// An agent acting while the person drives.
fn taken_over() -> CaptainError {
    err(
        ErrorCode::Forbidden,
        "the person has taken this browser over",
    )
    .with_hint(
        "reading (snapshot, screenshot, console) still works; wait until they hand it back (`capi browser release <task>`)",
    )
}

pub struct Browser {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    opts: BrowserOptions,
    sessions: tokio::sync::Mutex<HashMap<String, Arc<Session>>>,
    subs: Mutex<Vec<crate::bus::Subscription>>,
    timers: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Held while looking for an open allow-host ask and filing one.
    asking: Mutex<()>,
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

// --- params ---------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenParams {
    url: String,
    task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskOpt {
    task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskReq {
    task_id: String,
}

#[derive(Debug, Deserialize)]
struct TabParams {
    tab: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShotParams {
    tab: String,
    out: Option<String>,
    full_page: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RefParams {
    tab: String,
    #[serde(rename = "ref")]
    r: String,
}

#[derive(Debug, Deserialize)]
struct TypeParams {
    tab: String,
    #[serde(rename = "ref")]
    r: String,
    text: String,
    submit: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct GotoParams {
    tab: String,
    url: String,
}

#[derive(Debug, Deserialize)]
struct ConsoleParams {
    tab: String,
    since: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvidenceParams {
    tab: String,
    note: Option<String>,
    task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AllowParams {
    task_id: String,
    host: String,
    remove: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct FrameParams {
    tab: String,
    after: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct InputParams {
    tab: String,
    event: Value,
}

// --- results --------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabOut {
    id: String,
    root_task_id: String,
    run_id: Option<String>,
    url: String,
    title: String,
    opened_at: String,
}

#[derive(Debug, Serialize)]
struct Acted {
    url: String,
    title: String,
}

fn tab_out(root: &str, t: TabInfo) -> TabOut {
    TabOut {
        id: t.id,
        root_task_id: root.to_owned(),
        run_id: t.run_id,
        url: t.url,
        title: t.title,
        opened_at: t.opened_at,
    }
}

/// Whether the caller acts as an agent (its writes are limited) or as the person.
fn is_agent(call: &Call) -> bool {
    matches!(
        call.caller.kind,
        Role::Leader | Role::Worker | Role::Verifier
    )
}

impl Browser {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, opts: BrowserOptions) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            opts,
            sessions: tokio::sync::Mutex::new(HashMap::new()),
            subs: Mutex::new(Vec::new()),
            timers: Mutex::new(Vec::new()),
            asking: Mutex::new(()),
        })
    }

    fn ports(&self) -> Vec<u16> {
        let mut p = Vec::new();
        if let Some(w) = self.rt.web_ports() {
            p.push(w.port);
            p.extend(w.confirm_port);
        }
        if let Some(port) = self.rt.config.web_port {
            p.push(port);
            p.push(port.saturating_add(1));
        }
        p.sort_unstable();
        p.dedup();
        p
    }

    /// The top of a task's tree.
    fn root_of(&self, task: &str) -> Result<String, CaptainError> {
        let mut t = self.store.query(|c| c.scope_task(task))?;
        for _ in 0..64 {
            let Some(parent) = t.parent_id.clone() else {
                break;
            };
            t = self.store.query(|c| c.scope_task(&parent))?;
        }
        Ok(t.id)
    }

    /// The tree a call is about: an agent's own; the person and Captain name a task.
    fn tree_of_call(&self, call: &Call, task: Option<&str>) -> Result<String, CaptainError> {
        if is_agent(call) {
            let own = call
                .caller
                .run
                .as_ref()
                .and_then(|r| r.task_id.clone())
                .ok_or_else(|| err(ErrorCode::Forbidden, "this run has no task"))?;
            let root = self.root_of(&own)?;
            if let Some(t) = task
                && self.root_of(t)? != root
            {
                return Err(err(
                    ErrorCode::Forbidden,
                    format!("{t} is not in this run's task tree"),
                ));
            }
            return Ok(root);
        }
        let t = task.ok_or_else(|| {
            err(
                ErrorCode::Validation,
                "name the task whose browser this is (--task-id)",
            )
        })?;
        self.root_of(t)
    }

    fn tree_file(&self, root: &str) -> PathBuf {
        self.opts.profiles_dir.join(root).join("captain.json")
    }

    fn load_allow(&self, root: &str) -> Vec<String> {
        std::fs::read_to_string(self.tree_file(root))
            .ok()
            .and_then(|s| serde_json::from_str::<TreeFile>(&s).ok())
            .map(|f| f.allow_hosts)
            .unwrap_or_default()
    }

    fn save_allow(&self, root: &str, hosts: &[String]) -> Result<(), CaptainError> {
        let file = self.tree_file(root);
        let write = || -> std::io::Result<()> {
            if let Some(d) = file.parent() {
                std::fs::create_dir_all(d)?;
            }
            let tmp = file.with_extension("json.tmp");
            std::fs::write(
                &tmp,
                serde_json::to_vec_pretty(&TreeFile {
                    allow_hosts: hosts.to_vec(),
                })?,
            )?;
            std::fs::rename(tmp, &file)
        };
        write().map_err(|e| err(ErrorCode::Internal, format!("saving allowed hosts: {e}")))
    }

    fn record(&self, call: &Call, kind: &str, root: &str, payload: Value) {
        let Value::Object(payload) = payload else {
            return;
        };
        let p = BrowserRecordParams {
            kind: kind.to_owned(),
            root_task_id: root.to_owned(),
            payload,
        };
        if let Err(e) = self.store.command(call, |c, ctx| c.browser_record(ctx, &p)) {
            tracing::warn!(error = %e, kind, "browser event not recorded");
        }
    }

    async fn running(&self, root: &str) -> Option<Arc<Session>> {
        let mut map = self.sessions.lock().await;
        match map.get(root) {
            Some(s) if s.is_alive() => Some(Arc::clone(s)),
            Some(_) => {
                map.remove(root);
                None
            }
            None => None,
        }
    }

    /// The tree's browser, started if needed.
    async fn session(&self, root: &str) -> Result<Arc<Session>, CaptainError> {
        let mut map = self.sessions.lock().await;
        map.retain(|_, s| s.is_alive());
        if let Some(s) = map.get(root) {
            s.touch();
            return Ok(Arc::clone(s));
        }
        let cfg = self.opts.config();
        let max = cfg.max_running.unwrap_or(3).max(1);
        if map.len() >= max {
            // Finished tasks close their tabs but their Chrome stays for the idle time: it gives its
            // place up (its profile stays). Not one just started, whose first tab is on its way.
            let spare = map
                .iter()
                .filter(|(_, s)| s.tabs().is_empty() && s.idle_for() > SPARE_AFTER)
                .max_by_key(|(_, s)| s.idle_for())
                .map(|(root, _)| root.clone());
            if let Some(s) = spare.and_then(|root| map.remove(&root)) {
                tracing::info!(root = %s.root, "closing a browser without tabs to make room");
                s.stop().await;
            }
        }
        if map.len() >= max {
            let trees: Vec<&str> = map.keys().map(String::as_str).collect();
            return Err(err(
                ErrorCode::Conflict,
                format!("{} browsers are running already ({})", map.len(), trees.join(", ")),
            )
            .with_hint("capi browser stop <task> closes one; config.json browser.maxRunning raises the limit"));
        }
        let explicit = self.opts.chrome_env.clone().or(cfg.chrome.clone());
        let exe = chrome::find(
            explicit.as_deref(),
            self.opts.path_var.as_deref(),
            self.opts.user_home.as_deref(),
        )?;
        let dirs = SessionDirs::of(&self.opts.profiles_dir, root);
        let clock = self.rt.clock.clone();
        let s = Session::start(StartSpec {
            host_rules: self.opts.host_rules.as_deref(),
            root,
            exe: &exe,
            dirs: &dirs,
            headed: self.opts.headed_env.unwrap_or(cfg.headed),
            allow: self.load_allow(root),
            ports: self.ports(),
            now_iso: Arc::new(move || clock.now_iso()),
        })
        .await?;
        tracing::info!(root, headed = s.headed, chrome = %exe.display(), "browser started");
        map.insert(root.to_owned(), Arc::clone(&s));
        Ok(s)
    }

    /// The session holding a tab, after checking the caller may touch that tree.
    async fn tab_session(&self, call: &Call, tab: &str) -> Result<Arc<Session>, CaptainError> {
        let found = {
            let map = self.sessions.lock().await;
            map.values().find(|s| s.has_tab(tab)).cloned()
        };
        let s = found.ok_or_else(|| {
            err(ErrorCode::NotFound, format!("no browser tab {tab}"))
                .with_hint("capi browser list shows the open tabs; a browser closes when idle")
        })?;
        if is_agent(call) {
            let mine = self.tree_of_call(call, None)?;
            if mine != s.root {
                return Err(err(
                    ErrorCode::Forbidden,
                    format!("{tab} belongs to another task tree"),
                ));
            }
        }
        s.touch();
        Ok(s)
    }

    /// Before an agent acts: the person has not taken over, and the page is one it may act on.
    async fn agent_may_act(&self, call: &Call, s: &Session, tab: &str) -> Result<(), CaptainError> {
        if !is_agent(call) {
            // The person's own action takes the browser over.
            if s.set_control(Control::User) {
                self.record(
                    call,
                    "browser.control_changed",
                    &s.root,
                    json!({ "control": "user" }),
                );
            }
            return Ok(());
        }
        if s.control() == Control::User {
            return Err(taken_over());
        }
        let (url, _) = s.where_is(tab).await?;
        if let Ok(u) = url::Url::parse(&url)
            && !guards::agent_may_act_on(&u, &s.allow_hosts())
        {
            let hint = self.ask_to_allow(call, &s.root, host_ask::refused_host(&url));
            return Err(err(
                ErrorCode::Forbidden,
                format!(
                    "{}: agents may act only on localhost and this tree's allowed hosts",
                    u.host_str().unwrap_or(&url)
                ),
            )
            .with_hint(hint));
        }
        s.mark_agent_action();
        Ok(())
    }

    fn check_url(&self, call: &Call, s: &Session, url: &str) -> Result<(), CaptainError> {
        let r = if is_agent(call) {
            guards::check_agent_url(url, &s.allow_hosts(), s.ports())
        } else {
            guards::check_user_url(url, s.ports())
        };
        r.map(|_| ()).map_err(|e| {
            // `allow` widens only the host list: no hint for Captain's ports or a scheme refusal.
            let host_refusal = e.0.contains("allowed hosts");
            let mut ce = err(ErrorCode::Forbidden, e.0);
            if is_agent(call) && host_refusal {
                ce = ce.with_hint(self.ask_to_allow(call, &s.root, host_ask::refused_host(url)));
            }
            ce
        })
    }

    async fn open(&self, p: OpenParams, call: &Call) -> Result<Value, CaptainError> {
        let root = self.tree_of_call(call, p.task_id.as_deref())?;
        let ports = self.ports();
        // Check before Chrome starts: a refused URL should not cost a browser.
        let pre = if is_agent(call) {
            guards::check_agent_url(&p.url, &self.load_allow(&root), &ports)
        } else {
            guards::check_user_url(&p.url, &ports)
        };
        if let Err(e) = pre {
            let host_refusal = e.0.contains("allowed hosts");
            let mut ce = err(ErrorCode::Forbidden, e.0);
            if is_agent(call) && host_refusal {
                ce = ce.with_hint(self.ask_to_allow(call, &root, host_ask::refused_host(&p.url)));
            }
            return Err(ce);
        }
        let s = self.session(&root).await?;
        if is_agent(call) && s.control() == Control::User {
            return Err(taken_over());
        }
        // The web panel's Open drives from then on, and the panel has the button that hands back. A
        // real window has none: opening one to look or sign in shut the tree's agents out until
        // Chrome closed.
        if !is_agent(call) && !s.headed && s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                &root,
                json!({ "control": "user" }),
            );
        }
        let run_id = call.caller.run.as_ref().map(|r| r.id.clone());
        let tab = s.new_tab(run_id, !is_agent(call)).await?;
        if is_agent(call) {
            s.mark_agent_action();
        }
        let tab = if p.url == "about:blank" {
            tab
        } else {
            match s.navigate(&tab.id, &p.url).await {
                Ok((url, title)) => TabInfo { url, title, ..tab },
                Err(e) => {
                    let _ = s.close_tab(&tab.id).await;
                    return Err(e);
                }
            }
        };
        self.record(
            call,
            "browser.opened",
            &root,
            json!({ "tabId": tab.id, "url": tab.url }),
        );
        Ok(json!({ "tab": tab_out(&root, tab) }))
    }

    async fn list(&self, p: TaskOpt, call: &Call) -> Result<Value, CaptainError> {
        let root = self.tree_of_call(call, p.task_id.as_deref())?;
        let cfg = self.opts.config();
        let (state, headed, control, allow, tabs) = match self.running(&root).await {
            Some(s) => (
                "running",
                s.headed,
                s.control(),
                s.allow_hosts(),
                s.tabs()
                    .into_iter()
                    .map(|t| tab_out(&root, t))
                    .collect::<Vec<_>>(),
            ),
            None => (
                "stopped",
                self.opts.headed_env.unwrap_or(cfg.headed),
                Control::Agent,
                self.load_allow(&root),
                Vec::new(),
            ),
        };
        Ok(json!({ "session": {
            "rootTaskId": root, "state": state, "headed": headed, "control": control.as_str(),
            "allowHosts": allow, "tabs": tabs,
        }}))
    }

    async fn snapshot(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let (url, title) = s.where_is(&p.tab).await?;
        let (text, refs) = s.snapshot(&p.tab).await?;
        let fenced =
            crate::domains::subscriptions::service::fence(&format!("page {url}"), &text, 120_000);
        Ok(json!({ "url": url, "title": title, "text": fenced, "refs": refs }))
    }

    fn shot_path(
        &self,
        call: &Call,
        tab: &str,
        out: Option<&str>,
    ) -> Result<PathBuf, CaptainError> {
        let stamp = self.rt.clock.now_iso().replace([':', '.'], "-");
        let Some(out) = out else {
            // Not the run directory: agents may not read `<home>/runs` (sandbox), and they must be
            // able to look at what they shot.
            let who = call.caller.run.as_ref().map_or("user", |r| r.id.as_str());
            let dir = self.opts.artifacts_dir.join("shots").join(who);
            return Ok(dir.join(format!("{tab}-{stamp}.png")));
        };
        let path = PathBuf::from(out);
        if !path.is_absolute() {
            return Err(err(ErrorCode::Validation, "--out must be an absolute path"));
        }
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(err(ErrorCode::Validation, "--out may not contain .."));
        }
        if path.extension().and_then(|e| e.to_str()) != Some("png") {
            return Err(err(ErrorCode::Validation, "--out must end in .png"));
        }
        if is_agent(call) {
            // The daemon writes the file, so an agent names only places it could write itself.
            let ok = path.starts_with(&self.opts.worktrees_dir);
            if !ok {
                return Err(err(
                    ErrorCode::Forbidden,
                    "agents save screenshots in their worktree (or leave out --out)",
                )
                .with_hint("leave out --out to save under the Captain home's artifacts"));
            }
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(err(ErrorCode::Forbidden, "--out is a symbolic link"));
        }
        Ok(path)
    }

    fn write_png(path: &Path, bytes: &[u8]) -> Result<(), CaptainError> {
        let w = || -> std::io::Result<()> {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(path, bytes)
        };
        w().map_err(|e| {
            err(
                ErrorCode::Internal,
                format!("writing {}: {e}", path.display()),
            )
        })
    }

    async fn screenshot(&self, p: ShotParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let path = self.shot_path(call, &p.tab, p.out.as_deref())?;
        let bytes = s.screenshot(&p.tab, p.full_page.unwrap_or(false)).await?;
        Self::write_png(&path, &bytes)?;
        let (url, _) = s.where_is(&p.tab).await?;
        Ok(json!({ "path": path.display().to_string(), "url": url, "bytes": bytes.len() }))
    }

    fn acted(
        &self,
        call: &Call,
        s: &Session,
        tab: &str,
        action: &str,
        (url, title): (String, String),
    ) -> Value {
        self.record(
            call,
            "browser.acted",
            &s.root,
            json!({ "tabId": tab, "action": action, "url": url }),
        );
        serde_json::to_value(Acted { url, title }).unwrap_or(Value::Null)
    }

    async fn click(&self, p: RefParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        s.click(&p.tab, &p.r).await?;
        let at = s.where_is(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "click", at))
    }

    async fn type_text(&self, p: TypeParams, call: &Call) -> Result<Value, CaptainError> {
        if p.text.contains("{{secret:") {
            return Err(err(
                ErrorCode::Forbidden,
                "the shared browser never fills in secrets",
            )
            .with_hint("ask the person to sign in themselves (capi browser takeover)"));
        }
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        s.type_text(&p.tab, &p.r, &p.text, p.submit.unwrap_or(false))
            .await?;
        let at = s.where_is(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "type", at))
    }

    async fn goto(&self, p: GotoParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.check_url(call, &s, &p.url)?;
        self.agent_may_act_control(call, &s)?;
        let at = s.navigate(&p.tab, &p.url).await?;
        Ok(self.acted(call, &s, &p.tab, "goto", at))
    }

    /// goto and back check their target, not the page they leave.
    fn agent_may_act_control(&self, call: &Call, s: &Session) -> Result<(), CaptainError> {
        if is_agent(call) {
            if s.control() == Control::User {
                return Err(taken_over());
            }
            s.mark_agent_action();
        } else if s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                &s.root,
                json!({ "control": "user" }),
            );
        }
        Ok(())
    }

    async fn back(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act_control(call, &s)?;
        let agent = is_agent(call);
        let allow = s.allow_hosts();
        let ports = s.ports().to_vec();
        let at = s
            .back(&p.tab, |url| {
                let r = if agent {
                    guards::check_agent_url(url, &allow, &ports)
                } else {
                    guards::check_user_url(url, &ports)
                };
                r.map(|_| ()).map_err(|e| err(ErrorCode::Forbidden, e.0))
            })
            .await?;
        Ok(self.acted(call, &s, &p.tab, "back", at))
    }

    async fn reload(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        self.agent_may_act(call, &s, &p.tab).await?;
        let at = s.reload(&p.tab).await?;
        Ok(self.acted(call, &s, &p.tab, "reload", at))
    }

    async fn close(&self, p: TabParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        if is_agent(call) && s.control() == Control::User {
            return Err(taken_over());
        }
        let closed = s.close_tab(&p.tab).await?;
        self.record(call, "browser.closed", &s.root, json!({ "tabId": p.tab }));
        Ok(json!({ "closed": closed }))
    }

    async fn console(&self, p: ConsoleParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let (url, _) = s.where_is(&p.tab).await?;
        let (items, next) = s
            .console(&p.tab, p.since.unwrap_or(0))
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no browser tab {}", p.tab)))?;
        let source = format!("console of {url}");
        let entries: Vec<Value> = items
            .into_iter()
            .map(|e| {
                json!({ "seq": e.seq, "level": e.level, "at": e.at,
                    "text": crate::domains::subscriptions::service::fence(&source, &e.text, 4000) })
            })
            .collect();
        Ok(json!({ "entries": entries, "next": next }))
    }

    async fn evidence(&self, p: EvidenceParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let task = if is_agent(call) {
            let own = call.caller.run.as_ref().and_then(|r| r.task_id.clone());
            match (&p.task_id, own) {
                (Some(t), Some(o)) if self.store.query(|c| c.scope_task(t))?.id != o => {
                    return Err(err(
                        ErrorCode::Forbidden,
                        "agents record evidence on their own task",
                    ));
                }
                (_, Some(o)) => o,
                (_, None) => return Err(err(ErrorCode::Forbidden, "this run has no task")),
            }
        } else {
            let t = p.task_id.clone().unwrap_or_else(|| s.root.clone());
            let id = self.store.query(|c| c.scope_task(&t))?.id;
            if self.root_of(&id)? != s.root {
                return Err(err(
                    ErrorCode::Validation,
                    format!("{t} is not in this tab's task tree"),
                ));
            }
            id
        };
        let bytes = s.screenshot(&p.tab, false).await?;
        let stamp = self.rt.clock.now_iso().replace([':', '.'], "-");
        let path = self
            .opts
            .artifacts_dir
            .join(&task)
            .join(format!("{}-{stamp}.png", p.tab));
        Self::write_png(&path, &bytes)?;
        let (url, title) = s.where_is(&p.tab).await?;
        let mut text = format!("browser screenshot {} of {url} ({title})", path.display());
        if let Some(n) = p.note.as_deref().filter(|n| !n.is_empty()) {
            text = format!("{n}: {text}");
        }
        let lp = LogParams {
            id: task,
            kind: "evidence".into(),
            text,
        };
        let r = self.store.command(call, |c, ctx| c.task_log(ctx, &lp))?;
        Ok(json!({ "path": path.display().to_string(), "url": url, "seq": r.seq }))
    }

    async fn allow(&self, p: AllowParams, call: &Call) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let host = guards::normalize_host(&p.host);
        let mut hosts = match self.running(&root).await {
            Some(s) => s.allow_hosts(),
            None => self.load_allow(&root),
        };
        if p.remove.unwrap_or(false) {
            hosts.retain(|h| *h != host);
        } else if !hosts.contains(&host) {
            hosts.push(host);
        }
        self.save_allow(&root, &hosts)?;
        if let Some(s) = self.running(&root).await {
            s.set_allow_hosts(hosts.clone());
        }
        self.record(
            call,
            "browser.hosts_changed",
            &root,
            json!({ "allowHosts": hosts }),
        );
        Ok(json!({ "allowHosts": hosts }))
    }

    async fn set_control(
        &self,
        p: TaskReq,
        call: &Call,
        c: Control,
    ) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let s = self
            .running(&root)
            .await
            .ok_or_else(|| err(ErrorCode::Conflict, "this tree's browser is not running"))?;
        if s.set_control(c) {
            self.record(
                call,
                "browser.control_changed",
                &root,
                json!({ "control": c.as_str() }),
            );
        }
        Ok(json!({ "control": c.as_str() }))
    }

    async fn stop_tree(&self, p: TaskReq, _call: &Call) -> Result<Value, CaptainError> {
        let root = self.root_of(&p.task_id)?;
        let s = self.sessions.lock().await.remove(&root);
        let stopped = s.is_some();
        if let Some(s) = s {
            s.stop().await;
        }
        Ok(json!({ "stopped": stopped }))
    }

    async fn frame(&self, p: FrameParams, call: &Call) -> Result<Value, CaptainError> {
        let sess = self.tab_session(call, &p.tab).await?;
        let got = sess
            .frame(&p.tab, p.after.unwrap_or(0), Duration::ZERO)
            .await?;
        let tab = sess.tab(&p.tab)?;
        let (seq, data, width, height) = match got {
            Some(frame) => (
                frame.seq,
                frame.data.as_str().to_owned(),
                frame.width,
                frame.height,
            ),
            None => (p.after.unwrap_or(0), String::new(), 0.0, 0.0),
        };
        Ok(json!({
            "seq": seq, "data": data, "width": width, "height": height, "url": tab.url, "title": tab.title,
            "control": sess.control().as_str(), "agentActing": sess.agent_acting(),
        }))
    }

    async fn input(&self, p: InputParams, call: &Call) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        if s.set_control(Control::User) {
            self.record(
                call,
                "browser.control_changed",
                &s.root,
                json!({ "control": "user" }),
            );
        }
        s.input(&p.tab, &p.event).await?;
        Ok(json!({ "control": "user" }))
    }

    /// Archived or deleted trees: close their browser; a deleted tree's profile goes too (§5.9).
    async fn on_tasks_gone(&self, archived: Vec<String>, deleted: Vec<String>) {
        for id in archived.iter().chain(deleted.iter()) {
            let s = self.sessions.lock().await.remove(id);
            if let Some(s) = s {
                s.stop().await;
            }
        }
        for id in deleted {
            let dir = self.opts.profiles_dir.join(&id);
            if dir.is_dir()
                && let Err(e) = std::fs::remove_dir_all(&dir)
            {
                tracing::warn!(error = %e, dir = %dir.display(), "removing a deleted tree's browser profile");
            }
        }
    }

    async fn tick(&self) {
        let idle = self.opts.idle.unwrap_or_else(|| {
            let m = self.opts.config().idle_minutes.unwrap_or(10.0).max(0.5);
            Duration::from_secs_f64(m * 60.0)
        });
        let mut gone = Vec::new();
        {
            let mut map = self.sessions.lock().await;
            map.retain(|root, s| {
                s.stop_unwatched(Duration::from_secs(10));
                if !s.is_alive() {
                    tracing::warn!(root, "browser exited");
                    return false;
                }
                if s.idle_for() > idle {
                    gone.push(Arc::clone(s));
                    return false;
                }
                true
            });
        }
        for s in gone {
            tracing::info!(root = %s.root, "closing an idle browser");
            s.stop().await;
        }
    }

    fn kill_leftovers(&self) {
        for pid in chrome::leftovers(&self.opts.profiles_dir) {
            tracing::warn!(pid, "stopping a browser a previous daemon left running");
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }

    fn on_committed(
        b: &Committed,
        tx: &tokio::sync::mpsc::UnboundedSender<(Vec<String>, Vec<String>)>,
    ) {
        let mut archived = Vec::new();
        let mut deleted = Vec::new();
        for e in b.0.iter() {
            let kind = e.json.get("type").and_then(Value::as_str).unwrap_or("");
            let ids = || {
                let mut v = vec![e.entity_id.clone()];
                if let Some(a) = e
                    .json
                    .get("payload")
                    .and_then(|p| p.get("ids"))
                    .and_then(Value::as_array)
                {
                    v.extend(a.iter().filter_map(Value::as_str).map(str::to_owned));
                }
                v
            };
            match kind {
                "task.archived" => archived.extend(ids()),
                "task.deleted" => deleted.extend(ids()),
                _ => {}
            }
        }
        if !archived.is_empty() || !deleted.is_empty() {
            let _ = tx.send((archived, deleted));
        }
    }
}

macro_rules! handler {
    ($reg:expr, $me:expr, $name:literal, $p:ty, $f:ident) => {{
        let me = Arc::clone($me);
        $reg.method($name, move |p: $p, call: Call| {
            let me = Arc::clone(&me);
            async move { me.$f(p, &call).await }
        })?;
    }};
}

impl Domain for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        handler!(reg, &self, "browser.open", OpenParams, open);
        handler!(reg, &self, "browser.list", TaskOpt, list);
        handler!(reg, &self, "browser.snapshot", TabParams, snapshot);
        handler!(reg, &self, "browser.screenshot", ShotParams, screenshot);
        handler!(reg, &self, "browser.click", RefParams, click);
        handler!(reg, &self, "browser.type", TypeParams, type_text);
        handler!(reg, &self, "browser.goto", GotoParams, goto);
        handler!(reg, &self, "browser.back", TabParams, back);
        handler!(reg, &self, "browser.reload", TabParams, reload);
        handler!(reg, &self, "browser.close", TabParams, close);
        handler!(reg, &self, "browser.console", ConsoleParams, console);
        handler!(reg, &self, "browser.evidence", EvidenceParams, evidence);
        handler!(reg, &self, "browser.allow", AllowParams, allow);
        handler!(reg, &self, "browser.stop", TaskReq, stop_tree);
        handler!(reg, &self, "browser.frame", FrameParams, frame);
        handler!(reg, &self, "browser.input", InputParams, input);
        let me = Arc::clone(&self);
        reg.method("browser.takeover", move |p: TaskReq, call: Call| {
            let me = Arc::clone(&me);
            async move { me.set_control(p, &call, Control::User).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("browser.release", move |p: TaskReq, call: Call| {
            let me = Arc::clone(&me);
            async move { me.set_control(p, &call, Control::Agent).await }
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            self.kill_leftovers();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let sub = self
                .rt
                .bus
                .on(move |b: &Committed| Self::on_committed(b, &tx));
            let weak = Arc::downgrade(&self);
            let answered = self.rt.bus.on(move |b: &Committed| {
                let ids = host_ask::answered_by_user(b);
                if let (false, Some(me)) = (ids.is_empty(), weak.upgrade()) {
                    tokio::spawn(async move {
                        for id in ids {
                            me.on_answered(&id).await;
                        }
                    });
                }
            });
            self.subs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend([sub, answered]);
            let weak = Arc::downgrade(&self);
            let gone = tokio::spawn(async move {
                while let Some((a, d)) = rx.recv().await {
                    let Some(me) = weak.upgrade() else { break };
                    me.on_tasks_gone(a, d).await;
                }
            });
            let weak = Arc::downgrade(&self);
            let shutdown = self.rt.shutdown.clone();
            let every = self.opts.tick;
            let ticker = tokio::spawn(async move {
                let mut t = tokio::time::interval(every);
                loop {
                    tokio::select! {
                        () = shutdown.cancelled() => break,
                        _ = t.tick() => {}
                    }
                    let Some(me) = weak.upgrade() else { break };
                    me.tick().await;
                }
            });
            self.timers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend([gone, ticker]);
            Ok(())
        })
    }

    /// Every Chrome closes with the daemon (§20.1): profiles stay, tabs do not.
    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            self.subs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            for t in
                std::mem::take(&mut *self.timers.lock().unwrap_or_else(PoisonError::into_inner))
            {
                t.abort();
            }
            let all: Vec<Arc<Session>> =
                self.sessions.lock().await.drain().map(|(_, s)| s).collect();
            for s in all {
                s.stop().await;
            }
        })
    }
}
