//! Connectors (TECH_DESIGN §15): MCP servers the daemon signs in to on the person's behalf. Agents
//! get a proxy URL on the daemon's loopback port and their own run token; the proxy checks the
//! run's role and adds the real access token, refreshing it as needed. No token reaches an agent.
//!
//! State is two files, the same ones the TS daemon wrote: `connectors.json` (anyone may read it)
//! and `secrets/connectors/<name>.json` (0600, tokens). A hand-registered client's secret is
//! `secrets/connectors/<name>.client-secret`, written by the person, so it never passes through
//! the protocol.

mod access;
mod files;
pub mod oauth;
mod proxy;
mod shown;
mod sign_in;
mod sign_in_card;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::task::TaskTracker;

use crate::clock::{Clock, iso_from_ms};
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::store::Store;
use files::io_err;
use oauth::{
    AuthorizeRequest, ConnectorSecret, Remote, TokenError, authorize_url, pkce, random_b64url,
};

pub use proxy::router;
pub use sign_in::{CallbackPage, Login};

/// Picking a site and reading the consent page takes a while; the code itself is short-lived.
const LOGIN_TTL_MS: i64 = 30 * 60_000;
/// Expired logins are kept this long so a late return can say which connector failed.
const LOGIN_KEEP_MS: i64 = 24 * 60 * 60_000;
/// Refresh this long before the token says it expires.
const REFRESH_EARLY_MS: i64 = 60_000;

/// The roles a connector can be offered to (the person and external callers have no MCP config).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Captain,
    Leader,
    Worker,
    Verifier,
}

impl AgentRole {
    #[must_use]
    pub fn is(self, role: Role) -> bool {
        matches!(
            (self, role),
            (Self::Captain, Role::Captain)
                | (Self::Leader, Role::Leader)
                | (Self::Worker, Role::Worker)
                | (Self::Verifier, Role::Verifier)
        )
    }
}

/// One entry of connectors.json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    name: String,
    url: String,
    roles: Vec<AgentRole>,
    #[serde(default)]
    auto_approve: Vec<String>,
    /// A client registered by hand (no dynamic registration, e.g. Slack).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    last_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct File {
    connectors: Vec<Stored>,
}

/// A connector as the protocol shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connector {
    pub name: String,
    pub url: String,
    pub roles: Vec<AgentRole>,
    pub auto_approve: Vec<String>,
    pub state: &'static str,
    pub expires_at: Option<String>,
    pub last_error: Option<String>,
}

/// A sign-in started but not finished: lives only in memory.
#[derive(Debug)]
struct Pending {
    name: String,
    /// connectors.json's URL when the sign-in started: the tokens are bound to it.
    resource: String,
    verifier: String,
    expires_at_ms: i64,
}

#[derive(Debug, Default)]
struct Logins {
    pending: HashMap<String, Pending>,
    /// States that already signed in, so a pasted copy of the same return can say so.
    finished: HashMap<String, String>,
}

/// The loopback web port, once bound (`None`: web server off).
pub type PortFn = Box<dyn Fn() -> Option<u16> + Send + Sync>;
/// A live run's token → its role.
pub type RunRoleFn = Box<dyn Fn(&str) -> Option<Role> + Send + Sync>;

pub struct Connectors {
    home: PathBuf,
    clock: Clock,
    /// MCP traffic (proxy, handshake): no overall timeout, answers may be streams.
    http: reqwest::Client,
    /// OAuth traffic, under its own rules (see [`Remote`]).
    remote: Remote,
    port: PortFn,
    run_role: RunRoleFn,
    logins: Mutex<Logins>,
    /// connectors.json and the secrets are read-modify-written by concurrent handlers.
    files: Mutex<()>,
    /// Where the person is asked to sign in again.
    cards: OnceLock<Arc<Store>>,
    /// One refresh per connector at a time.
    refreshing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Refreshes and sign-ins under way: a stop waits for them (see [`Self::to_the_end`]).
    saving: TaskTracker,
}

impl std::fmt::Debug for Connectors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connectors")
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

/// `connector.add` params.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddParams {
    pub name: String,
    pub url: String,
    /// TS (zod) defaults this to the Captain alone: a connector logs in as the person, so no other
    /// role gets its tools unless asked for (#249: `connector add` without --roles failed).
    #[serde(default = "default_roles")]
    pub roles: Vec<AgentRole>,
    pub auto_approve: Option<Vec<String>>,
    pub client_id: Option<String>,
    pub scopes: Option<Vec<String>>,
}

/// How long a stopping daemon waits for tokens on their way to their file.
const LAST_SAVE: std::time::Duration = std::time::Duration::from_secs(5);

fn default_roles() -> Vec<AgentRole> {
    vec![AgentRole::Captain]
}

#[derive(Debug, Deserialize)]
pub struct NameParams {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetParams {
    pub name: String,
    pub roles: Option<Vec<AgentRole>>,
    pub auto_approve: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct CompleteParams {
    pub url: String,
}

#[derive(Debug, Deserialize)]
pub struct Empty {}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding one of these leaves plain data behind; keep serving.
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The protocol's connector name pattern, `^[a-z][a-z0-9-]{0,31}$`.
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 32
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `^[A-Za-z0-9_-]{1,64}$`, the protocol's tool name pattern.
fn valid_tool(t: &str) -> bool {
    (1..=64).contains(&t.len())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl Stored {
    /// What `connector.add` would have refused. connectors.json can be edited by hand (or by
    /// anything that can write the home), so an entry is checked each time it is used.
    fn problem(&self) -> Option<String> {
        if !valid_name(&self.name) {
            return Some("bad name".into());
        }
        if let Err(e) = oauth::endpoint(&self.url, "url") {
            return Some(e);
        }
        if let Some(t) = self.auto_approve.iter().find(|t| !valid_tool(t)) {
            return Some(format!("bad autoApprove tool {t:?}"));
        }
        let id_ok = |id: &String| {
            (1..=200).contains(&id.len())
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        if self.client_id.as_ref().is_some_and(|id| !id_ok(id)) {
            return Some("bad clientId".into());
        }
        None
    }
}

fn not_found(name: &str) -> CaptainError {
    CaptainError::new(ErrorCode::NotFound, format!("no connector {name}"))
}

impl Connectors {
    #[must_use]
    pub fn new(
        home: PathBuf,
        clock: Clock,
        http: reqwest::Client,
        remote: Remote,
        port: PortFn,
        run_role: RunRoleFn,
    ) -> Arc<Self> {
        Arc::new(Self {
            home,
            clock,
            http,
            remote,
            port,
            run_role,
            logins: Mutex::default(),
            files: Mutex::default(),
            cards: OnceLock::new(),
            refreshing: Mutex::default(),
            saving: TaskTracker::new(),
        })
    }

    /// The client the daemon uses for remote MCP servers. No overall timeout: MCP answers may be
    /// event streams that stay open. Like `capi upgrade` it trusts the system's certificates too
    /// (reqwest's `rustls-tls-native-roots`), for networks that inspect HTTPS with their own root.
    pub fn default_http() -> Result<reqwest::Client, CaptainError> {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("http client: {e}")))
    }

    /// The client for sign-in and refresh.
    pub fn default_oauth() -> Result<Remote, CaptainError> {
        Remote::new(reqwest::Client::builder())
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e))
    }

    fn get(&self, name: &str) -> Result<Stored, CaptainError> {
        self.read_all()
            .into_iter()
            .find(|c| c.name == name)
            .ok_or_else(|| not_found(name))
    }

    fn view(&self, c: &Stored) -> Connector {
        let s = self.read_secret(&c.name);
        let signed_in = s
            .as_ref()
            .is_some_and(|s| s.access_token.is_some() || s.refresh_token.is_some());
        // Signed in, but no agent can reach it: the page must not say it is connected.
        let last_error = if signed_in && (self.port)().is_none() {
            Some("agents cannot use it: the daemon's local web port is not open (taken by another program, or CAPTAIN_WEB_PORT=off)".to_owned())
        } else {
            c.last_error.as_deref().map(shown::shown)
        };
        let state = if last_error.is_some() {
            "error"
        } else if signed_in {
            "connected"
        } else {
            "needs_login"
        };
        Connector {
            name: c.name.clone(),
            url: shown::shown(&c.url),
            roles: c.roles.clone(),
            auto_approve: c.auto_approve.clone(),
            state,
            expires_at: s.and_then(|s| s.expires_at_ms).map(iso_from_ms),
            last_error,
        }
    }

    fn update(&self, name: &str, change: impl FnOnce(&mut Stored)) -> Result<Stored, CaptainError> {
        let _g = lock(&self.files);
        self.update_held(name, change)
    }

    /// [`Self::update`] for a caller that holds `files`.
    fn update_held(
        &self,
        name: &str,
        change: impl FnOnce(&mut Stored),
    ) -> Result<Stored, CaptainError> {
        let mut all = self.read_raw();
        let cur = all
            .iter_mut()
            .find(|c| c.name == name && c.problem().is_none())
            .ok_or_else(|| not_found(name))?;
        change(cur);
        let next = cur.clone();
        self.write_all(all)?;
        Ok(next)
    }

    fn set_error(&self, name: &str, error: Option<String>) {
        if let Err(e) = self.update(name, |c| c.last_error = error) {
            tracing::warn!(connector = name, error = %e.body.message, "could not record connector state");
        }
    }

    #[must_use]
    pub fn list(&self) -> Vec<Connector> {
        self.read_all().iter().map(|c| self.view(c)).collect()
    }

    pub fn add(&self, p: AddParams) -> Result<Connector, CaptainError> {
        let _g = lock(&self.files);
        let mut all = self.read_raw();
        if all.iter().any(|c| c.name == p.name) {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("connector {} exists", p.name),
            ));
        }
        let c = Stored {
            name: p.name,
            url: p.url,
            roles: p.roles,
            auto_approve: p.auto_approve.unwrap_or_default(),
            client_id: p.client_id,
            scopes: p.scopes.unwrap_or_default(),
            last_error: None,
        };
        all.push(c.clone());
        self.write_all(all)?;
        Ok(self.view(&c))
    }

    pub fn set(
        &self,
        name: &str,
        roles: Option<Vec<AgentRole>>,
        auto_approve: Option<Vec<String>>,
    ) -> Result<Connector, CaptainError> {
        let c = self.update(name, |c| {
            if let Some(r) = roles {
                c.roles = r;
            }
            if let Some(a) = auto_approve {
                c.auto_approve = a;
            }
        })?;
        Ok(self.view(&c))
    }

    /// Tools that run without asking, per connector, and the only ones the proxy lets through.
    /// Empty by default: a connector signs in as the person, so its write tools (create issue,
    /// edit page) would otherwise act as them unasked.
    #[must_use]
    pub fn auto_approve_for(&self, names: &[String]) -> BTreeMap<String, Vec<String>> {
        self.read_all()
            .into_iter()
            .filter(|c| names.contains(&c.name) && !c.auto_approve.is_empty())
            .map(|c| (c.name, c.auto_approve))
            .collect()
    }

    pub fn remove(&self, name: &str) -> Result<bool, CaptainError> {
        let _g = lock(&self.files);
        let all = self.read_raw();
        if !all.iter().any(|c| c.name == name) {
            return Ok(false);
        }
        self.write_all(all.into_iter().filter(|c| c.name != name).collect())?;
        self.close_sign_in_card(name, "connector removed");
        let f = self.secret_file(name);
        match std::fs::remove_file(&f) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(io_err(&f, &e)),
        }
    }

    /// `mcpServers` entries for a run of `role`: proxy URLs, authenticated with the run's own
    /// token.
    #[must_use]
    pub fn servers_for(&self, role: Role, run_token: &str) -> serde_json::Map<String, Value> {
        let mut out = serde_json::Map::new();
        let Some(port) = (self.port)() else {
            return out;
        };
        for c in self.read_all() {
            // An error with tokens still goes in: its first good call through the proxy clears it.
            let has_tokens = self
                .read_secret(&c.name)
                .is_some_and(|s| s.access_token.is_some() || s.refresh_token.is_some());
            if !has_tokens || !c.roles.iter().any(|r| r.is(role)) {
                continue;
            }
            out.insert(
                c.name.clone(),
                json!({
                    "type": "http",
                    "url": format!("http://127.0.0.1:{port}/mcp/{}", c.name),
                    "headers": { "Authorization": format!("Bearer {run_token}") },
                }),
            );
        }
        out
    }
}

/// The runs domain asks for the proxy servers when it writes an agent's MCP config.
impl crate::domains::runs::agent_setup::McpServerSource for Connectors {
    fn servers_for(
        &self,
        role: captain_core::RunRole,
        run_token: &str,
    ) -> serde_json::Map<String, Value> {
        Self::servers_for(self, role_of(role), run_token)
    }

    fn auto_approve_for(&self, names: &[String]) -> BTreeMap<String, Vec<String>> {
        Self::auto_approve_for(self, names)
    }
}

/// A run's role as the protocol names it.
#[must_use]
pub const fn role_of(role: captain_core::RunRole) -> Role {
    match role {
        captain_core::RunRole::Captain => Role::Captain,
        captain_core::RunRole::Leader => Role::Leader,
        captain_core::RunRole::Worker => Role::Worker,
        captain_core::RunRole::Verifier => Role::Verifier,
    }
}

#[derive(Debug, Serialize)]
struct Items {
    items: Vec<Connector>,
}

#[derive(Debug, Serialize)]
struct One {
    connector: Connector,
}

#[derive(Debug, Serialize)]
struct Removed {
    removed: bool,
}

impl Domain for Connectors {
    fn name(&self) -> &'static str {
        "connectors"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.http(router(&self));
        let me = Arc::clone(&self);
        reg.sync("connector.list", move |_: Empty, _: &Call| {
            me.readable()?;
            Ok(Items { items: me.list() })
        })?;
        let me = Arc::clone(&self);
        reg.sync("connector.add", move |p: AddParams, _: &Call| {
            Ok(One {
                connector: me.add(p)?,
            })
        })?;
        let me = Arc::clone(&self);
        reg.method("connector.login", move |p: NameParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.login(&p.name).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("connector.complete", move |p: CompleteParams, _: Call| {
            let me = Arc::clone(&me);
            async move {
                Ok(One {
                    connector: me.complete(&p.url).await?,
                })
            }
        })?;
        let me = Arc::clone(&self);
        reg.sync("connector.set", move |p: SetParams, _: &Call| {
            Ok(One {
                connector: me.set(&p.name, p.roles, p.auto_approve)?,
            })
        })?;
        let me = Arc::clone(&self);
        reg.sync("connector.remove", move |p: NameParams, _: &Call| {
            Ok(Removed {
                removed: me.remove(&p.name)?,
            })
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            self.saving.close();
            if tokio::time::timeout(LAST_SAVE, self.saving.wait())
                .await
                .is_err()
            {
                tracing::warn!("a connector's sign-in was still under way at the stop");
            }
        })
    }
}

#[cfg(test)]
mod tests;
