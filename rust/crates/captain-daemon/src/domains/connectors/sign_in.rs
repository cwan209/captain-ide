//! Signing in to a connector: the consent page, the pasted or returned code, the first handshake.

use std::collections::HashMap;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use serde_json::json;
use url::Url;

use super::{
    AuthorizeRequest, Connector, ConnectorSecret, Connectors, LOGIN_KEEP_MS, LOGIN_TTL_MS, Pending,
    authorize_url, lock, not_found, pkce, random_b64url, shown,
};
use crate::clock::iso_from_ms;

/// How long a server may take to answer the first MCP message after a sign-in.
const HANDSHAKE: Duration = Duration::from_secs(30);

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

pub(super) fn page(status: u16, text: impl Into<String>) -> CallbackPage {
    CallbackPage {
        status,
        text: text.into(),
    }
}

impl Connectors {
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

    pub(super) async fn finish_sign_in(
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
        let refused = self.handshake(&p.resource, &access, HANDSHAKE).await;
        if let Some(refused) = refused {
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
    /// answered. The browser and `connector.complete` wait for it, so not longer than `patience`.
    pub(super) async fn handshake(
        &self,
        url: &str,
        token: &str,
        patience: Duration,
    ) -> Option<String> {
        tokio::time::timeout(patience, self.initialize(url, token))
            .await
            .unwrap_or_else(|_| {
                Some(format!(
                    "signed in, but the server could not be reached: no answer in {} s",
                    patience.as_secs()
                ))
            })
    }

    async fn initialize(&self, url: &str, token: &str) -> Option<String> {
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
            Ok(mut r) => {
                let status = r.status().as_u16();
                // Only its start is shown, and it may never end.
                let mut text = Vec::new();
                while text.len() < 1600
                    && let Ok(Some(chunk)) = r.chunk().await
                {
                    text.extend_from_slice(&chunk);
                }
                let text: String = String::from_utf8_lossy(&text).chars().take(400).collect();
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
}
