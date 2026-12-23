//! Connectors (TECH_DESIGN §15): MCP servers the daemon signs in to on the person's behalf. Agents
//! get a proxy URL on the daemon's loopback port and their own run token; the proxy checks the
//! run's role and adds the real access token, refreshing it as needed. No token reaches an agent.
//!
//! State is two files, the same ones the TS daemon wrote: `connectors.json` (anyone may read it)
//! and `secrets/connectors/<name>.json` (0600, tokens). A hand-registered client's secret is
//! `secrets/connectors/<name>.client-secret`, written by the person, so it never passes through
//! the protocol.

pub mod oauth;
mod proxy;
mod shown;
mod sign_in_card;

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::clock::{Clock, iso_from_ms};
use crate::domain::{Call, Domain, Registry};
use crate::store::Store;
use oauth::{
    AuthorizeRequest, ConnectorSecret, Remote, TokenError, authorize_url, pkce, random_b64url,
};

pub use proxy::router;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub authorize_url: String,
    pub expires_at: String,
}

/// What the browser sees after the OAuth redirect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackPage {
    pub status: u16,
    pub text: String,
}

fn page(status: u16, text: impl Into<String>) -> CallbackPage {
    CallbackPage {
        status,
        text: text.into(),
    }
}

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

fn io_err(path: &Path, e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("{}: {e}", path.display()))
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

    fn file(&self) -> PathBuf {
        self.home.join("connectors.json")
    }

    fn secrets_dir(&self) -> PathBuf {
        self.home.join("secrets").join("connectors")
    }

    fn secret_file(&self, name: &str) -> PathBuf {
        self.secrets_dir().join(format!("{name}.json"))
    }

    /// Every entry, as written: for read-modify-write, so a bad entry is kept, not lost.
    fn read_raw(&self) -> Vec<Stored> {
        std::fs::read(self.file())
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .map(|f| f.connectors)
            .unwrap_or_default()
    }

    /// The entries that may be used; the others are left out (and logged).
    fn read_all(&self) -> Vec<Stored> {
        self.read_raw()
            .into_iter()
            .filter(|c| match c.problem() {
                None => true,
                Some(problem) => {
                    tracing::warn!(
                        connector = c.name,
                        problem,
                        "connectors.json entry left out"
                    );
                    false
                }
            })
            .collect()
    }

    fn write_all(&self, items: Vec<Stored>) -> Result<(), CaptainError> {
        let mut text = serde_json::to_string_pretty(&File { connectors: items })
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        text.push('\n');
        atomic_write(&self.file(), text.as_bytes())
    }

    fn manual_client_secret(&self, name: &str) -> Option<String> {
        let f = self.secrets_dir().join(format!("{name}.client-secret"));
        let v = std::fs::read_to_string(f).ok()?;
        let v = v.trim();
        (!v.is_empty()).then(|| v.to_owned())
    }

    fn read_secret(&self, name: &str) -> Option<ConnectorSecret> {
        let b = std::fs::read(self.secret_file(name)).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// Writes the secret of a connector that still exists: one removed during its sign-in leaves
    /// no tokens behind.
    fn save_secret(&self, name: &str, s: &ConnectorSecret) -> Result<(), CaptainError> {
        let _g = lock(&self.files);
        self.get(name)?;
        self.write_secret(name, s)
    }

    /// Writes `after` only over `before`. False: a new sign-in or a removal came in between, and
    /// what was made from `before` (another account's tokens, maybe) must not replace it.
    fn replace_secret(
        &self,
        name: &str,
        before: &ConnectorSecret,
        after: &ConnectorSecret,
    ) -> Result<bool, CaptainError> {
        let _g = lock(&self.files);
        if self.read_secret(name).as_ref() != Some(before) {
            return Ok(false);
        }
        self.write_secret(name, after)?;
        Ok(true)
    }

    fn write_secret(&self, name: &str, s: &ConnectorSecret) -> Result<(), CaptainError> {
        let dir = self.secrets_dir();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| io_err(&dir, &e))?;
        let mut text = serde_json::to_string(s)
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?;
        text.push('\n');
        atomic_write(&self.secret_file(name), text.as_bytes())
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

    /// Records why a refresh of `before` failed, unless the person signed in again meanwhile
    /// (false): the old account's failure says nothing about the new sign-in.
    fn refresh_failed(&self, name: &str, before: &ConnectorSecret, error: String) -> bool {
        let _g = lock(&self.files);
        if self.read_secret(name).as_ref() != Some(before) {
            return false;
        }
        if let Err(e) = self.update_held(name, |c| c.last_error = Some(error)) {
            tracing::warn!(connector = name, error = %e.body.message, "could not record connector state");
        }
        true
    }

    /// It works (again): no error to show, no card to answer.
    fn works(&self, name: &str) {
        self.set_error(name, None);
        self.close_sign_in_card(name, "signed in");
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

    pub fn redirect_uri(&self) -> Result<String, CaptainError> {
        let Some(port) = (self.port)() else {
            return Err(CaptainError::new(
                ErrorCode::DaemonUnavailable,
                "connectors need the daemon web port for the sign-in redirect",
            )
            .with_hint("CAPTAIN_WEB_PORT is off or its port is taken; see the daemon log"));
        };
        Ok(format!("http://127.0.0.1:{port}/oauth/callback"))
    }

    /// Step 1: find the authorization server, register once, return the page to open.
    pub async fn login(&self, name: &str) -> Result<Login, CaptainError> {
        let c = self.get(name)?;
        let redirect_uri = self.redirect_uri()?;
        let mut secret = self.read_secret(name);
        let must_register = match &secret {
            None => true,
            Some(s) => {
                s.redirect_uri != redirect_uri
                    || c.client_id.as_ref().is_some_and(|id| *id != s.client_id)
                    // A new address may sign in somewhere else entirely.
                    || s.resource.as_ref().is_some_and(|r| *r != c.url)
            }
        };
        if must_register {
            // Kept in lastError too: a sign-in that never started is otherwise forgotten, and
            // the TUI and web pages show the connector as merely not signed in (#260).
            let auth = self.remote.discover(&c.url).await.map_err(|e| {
                let msg = shown::shown(&format!("cannot find how {} signs in: {e}", c.url));
                self.set_error(name, Some(msg.clone()));
                CaptainError::new(ErrorCode::Validation, msg)
            })?;
            let (client_id, client_secret) = match &c.client_id {
                Some(id) => (id.clone(), self.manual_client_secret(name)),
                None => self
                    .remote
                    .register(&auth, &redirect_uri)
                    .await
                    .map_err(|e| {
                        self.set_error(name, Some(format!("client registration failed: {e}")));
                        CaptainError::new(ErrorCode::Internal, e)
                    })?,
            };
            let s = ConnectorSecret {
                auth_server: auth,
                client_id,
                client_secret,
                redirect_uri: redirect_uri.clone(),
                resource: Some(c.url.clone()),
                access_token: None,
                refresh_token: None,
                expires_at_ms: None,
            };
            self.save_secret(name, &s)?;
            secret = Some(s);
        }
        let Some(secret) = secret else {
            return Err(CaptainError::new(ErrorCode::Internal, "no client"));
        };
        let (verifier, challenge) = pkce();
        let state = random_b64url(24);
        let now = self.clock.now_ms();
        let expires_at_ms = now + LOGIN_TTL_MS;
        {
            let mut l = lock(&self.logins);
            l.pending
                .retain(|_, p| p.expires_at_ms + LOGIN_KEEP_MS >= now);
            l.pending.insert(
                state.clone(),
                Pending {
                    name: name.to_owned(),
                    resource: c.url.clone(),
                    verifier,
                    expires_at_ms,
                },
            );
        }
        // An old failure would read as `error` and stop the app from waiting for this sign-in. With
        // tokens it would read as connected instead, before anyone signed in: that one stays.
        let signed_in = secret.access_token.is_some() || secret.refresh_token.is_some();
        if c.last_error.is_some() && !signed_in {
            self.update(name, |x| x.last_error = None)?;
        }
        let url = authorize_url(&AuthorizeRequest {
            auth: &secret.auth_server,
            client_id: &secret.client_id,
            redirect_uri: &redirect_uri,
            challenge: &challenge,
            state: &state,
            resource: &c.url,
            scopes: &c.scopes,
        })
        .map_err(|e| CaptainError::new(ErrorCode::Internal, e))?;
        Ok(Login {
            authorize_url: url,
            expires_at: iso_from_ms(expires_at_ms),
        })
    }

    /// Step 2 when the browser was on another device: its 127.0.0.1 is not this machine, so the
    /// person pastes the address it landed on. The state ties it to a login started here.
    pub async fn complete(&self, pasted: &str) -> Result<Connector, CaptainError> {
        let u = Url::parse(pasted.trim())
            .ok()
            .filter(|u| u.path() == "/oauth/callback")
            .ok_or_else(|| {
                CaptainError::new(
                    ErrorCode::Validation,
                    "paste the whole address, ending in /oauth/callback?…",
                )
            })?;
        let params: HashMap<String, String> = u.query_pairs().into_owned().collect();
        let state = params.get("state").cloned().unwrap_or_default();
        let (done, name) = {
            let l = lock(&self.logins);
            (
                l.finished.get(&state).cloned(),
                l.pending.get(&state).map(|p| p.name.clone()),
            )
        };
        // The browser reached the daemon itself (it was on this machine): nothing left to do.
        if let Some(done) = done
            && let Some(c) = self.list().into_iter().find(|c| c.name == done)
        {
            return Ok(c);
        }
        let r = self.callback(&params).await;
        let Some(name) = name.filter(|_| r.status == 200) else {
            return Err(CaptainError::new(ErrorCode::Validation, r.text));
        };
        self.list()
            .into_iter()
            .find(|c| c.name == name)
            .ok_or_else(|| not_found(&name))
    }

    /// Step 2: the browser comes back with a code.
    pub async fn callback(&self, params: &HashMap<String, String>) -> CallbackPage {
        let state = params.get("state").map_or("", String::as_str);
        let Some(p) = lock(&self.logins).pending.remove(state) else {
            tracing::warn!("connector sign-in returned with an unknown state");
            return page(400, "This sign-in link is unknown. Start again in Captain.");
        };
        if p.expires_at_ms < self.clock.now_ms() {
            tracing::warn!(
                connector = p.name,
                "connector sign-in returned after its link expired"
            );
            self.set_error(
                &p.name,
                Some("the sign-in link expired; sign in again".into()),
            );
            return page(
                400,
                format!(
                    "This sign-in link for {} expired. Start again in Captain.",
                    p.name
                ),
            );
        }
        if let Some(error) = params.get("error") {
            self.set_error(&p.name, Some(format!("sign-in refused: {error}")));
            return page(
                400,
                format!("Sign-in for {} was refused ({error}).", p.name),
            );
        }
        let (Some(code), Some(secret)) = (params.get("code"), self.read_secret(&p.name)) else {
            return page(400, "No code in the reply.");
        };
        match self.finish_sign_in(&p, code, secret).await {
            Ok(()) => {
                let mut l = lock(&self.logins);
                if l.finished.len() > 100 {
                    l.finished.clear();
                }
                l.finished.insert(state.to_owned(), p.name.clone());
                page(
                    200,
                    format!("{} is connected. You can close this tab.", p.name),
                )
            }
            Err(e) => {
                self.set_error(&p.name, Some(e.clone()));
                page(502, format!("Sign-in for {} failed: {e}", p.name))
            }
        }
    }

    async fn finish_sign_in(
        &self,
        p: &Pending,
        code: &str,
        secret: ConnectorSecret,
    ) -> Result<(), String> {
        if secret.resource.as_ref().is_some_and(|r| *r != p.resource) {
            return Err("the connector's address changed during sign-in; sign in again".into());
        }
        let tokens = self
            .remote
            .exchange_code(&secret, code, &p.verifier, &p.resource, self.clock.now_ms())
            .await?;
        let access = tokens.access_token.clone();
        self.save_secret(
            &p.name,
            &ConnectorSecret {
                access_token: Some(tokens.access_token),
                refresh_token: tokens.refresh_token,
                expires_at_ms: tokens.expires_at_ms,
                resource: Some(p.resource.clone()),
                ..secret
            },
        )
        .map_err(|e| e.body.message)?;
        self.update(&p.name, |x| x.last_error = None)
            .map_err(|e| e.body.message)?;
        self.close_sign_in_card(&p.name, "signed in");
        tracing::info!(connector = p.name, "connector signed in");
        // Signed in is not the same as usable: Slack refuses apps without MCP access turned on.
        if let Some(refused) = self.handshake(&p.resource, &access).await {
            tracing::warn!(
                connector = p.name,
                refused,
                "connector signed in but the server refused MCP"
            );
            self.set_error(&p.name, Some(refused));
        }
        Ok(())
    }

    /// An MCP initialize with the new token: the server's refusal as text, or `None` when it
    /// answered.
    async fn handshake(&self, url: &str, token: &str) -> Option<String> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "captain", "version": "0" },
            },
        });
        let res = self
            .http
            .post(url)
            .bearer_auth(token)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body.to_string())
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => None,
            Ok(r) => {
                let status = r.status().as_u16();
                let text = r.text().await.unwrap_or_default();
                let text: String = text.chars().take(400).collect();
                let text = text.trim();
                Some(if text.is_empty() {
                    format!("signed in, but the server refused MCP (HTTP {status})")
                } else {
                    format!("signed in, but the server refused MCP (HTTP {status}): {text}")
                })
            }
            Err(e) => Some(format!(
                "signed in, but the server could not be reached: {e}"
            )),
        }
    }

    /// A usable access token, refreshed if it is about to expire. `failed`: the token the remote
    /// just refused, so refresh even if it looks fresh (unless another call already did).
    pub async fn access_token(&self, name: &str, failed: Option<&str>) -> Result<String, String> {
        self.access(name, failed).await.map(|(token, _)| token)
    }

    /// [`Self::access_token`] and the URL it may be sent to: the one it was issued for, which
    /// must still be connectors.json's. A changed URL is refused rather than followed, since
    /// whoever edited the file would otherwise receive the person's token.
    pub async fn access(
        &self,
        name: &str,
        failed: Option<&str>,
    ) -> Result<(String, String), String> {
        let lock_for_name = {
            let mut r = lock(&self.refreshing);
            Arc::clone(r.entry(name.to_owned()).or_default())
        };
        let _one = lock_for_name.lock().await;
        for _ in 0..3 {
            if let Some(got) = self.access_once(name, failed).await? {
                return Ok(got);
            }
        }
        Err("the sign-in keeps changing; try again".into())
    }

    /// `None`: the person signed in again while this refreshed the old sign-in, so look again.
    async fn access_once(
        &self,
        name: &str,
        failed: Option<&str>,
    ) -> Result<Option<(String, String)>, String> {
        let c = self.get(name).map_err(|e| e.body.message)?;
        let mut s = self.read_secret(name).ok_or("not signed in")?;
        let Some(token) = s.access_token.clone() else {
            return Err("not signed in".into());
        };
        let url = match &s.resource {
            Some(bound) if *bound == c.url => bound.clone(),
            Some(bound) => {
                let e = shown::shown(&format!(
                    "its address changed from {bound} to {} since sign-in; sign in again \
                     (capi connector login {name})",
                    c.url
                ));
                self.set_error(name, Some(e.clone()));
                return Err(e);
            }
            None => {
                // Signed in before the URL was kept (TS daemon, earlier Rust): every call so far
                // trusted connectors.json, so trust it this once and pin it from now on.
                let before = s.clone();
                s.resource = Some(c.url.clone());
                let pinned = self.replace_secret(name, &before, &s);
                if !pinned.map_err(|e| e.body.message)? {
                    return Ok(None);
                }
                c.url.clone()
            }
        };
        let stale = s
            .expires_at_ms
            .is_some_and(|at| at - REFRESH_EARLY_MS < self.clock.now_ms());
        let refused = failed.is_some_and(|f| f == token);
        if !stale && !refused {
            return Ok(Some((token, url)));
        }
        match self.remote.refresh(&s, &url, self.clock.now_ms()).await {
            Ok(t) => {
                let access = t.access_token.clone();
                let next = ConnectorSecret {
                    access_token: Some(t.access_token),
                    refresh_token: t.refresh_token.or_else(|| s.refresh_token.clone()),
                    expires_at_ms: t.expires_at_ms,
                    ..s.clone()
                };
                let kept = self.replace_secret(name, &s, &next);
                if !kept.map_err(|e| e.body.message)? {
                    return Ok(None);
                }
                if c.last_error.is_some() {
                    self.works(name);
                }
                Ok(Some((access, url)))
            }
            Err(TokenError::Refused(e)) => {
                tracing::warn!(connector = name, error = e, "connector sign-in ended");
                let ended = sign_in_card::ended(name);
                if !self.refresh_failed(name, &s, ended.clone()) {
                    return Ok(None);
                }
                // Told once: a card the person closed does not come back with every call.
                if c.last_error.as_ref() != Some(&ended) {
                    self.ask_to_sign_in(name);
                    // Signed in while the card was being made: it has nothing to ask.
                    if self.read_secret(name).as_ref() != Some(&s) {
                        self.close_sign_in_card(name, "signed in");
                    }
                }
                Err(ended)
            }
            Err(TokenError::Failed(e)) => {
                if !self.refresh_failed(name, &s, format!("refresh failed: {e}")) {
                    return Ok(None);
                }
                Err(e)
            }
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

/// Writes `path` whole or not at all. Login, sign-in and refresh write the same files from
/// concurrent handlers: each gets its own temp file (`create_new`, never someone else's half-written
/// one), and the rename that publishes it comes after the bytes are on disk.
fn atomic_write(path: &Path, content: &[u8]) -> Result<(), CaptainError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", random_b64url(12)));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content)?;
        f.sync_all()
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(io_err(&tmp, &e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_err(path, &e)
    })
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
}

#[cfg(test)]
mod tests;
