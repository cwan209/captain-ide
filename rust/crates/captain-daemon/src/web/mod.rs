//! The browser shell (TECH_DESIGN §9.4, §22.6): sign-in, the confirm page for destructive calls,
//! the HTTP/WebSocket server, and the `web.*` methods. [`Web`] is a domain the daemon always adds;
//! the server starts once the domains have started, when `CAPTAIN_WEB_PORT` is not `off`.

pub mod auth;
pub mod confirm;
mod confirm_page;
mod listen;
pub mod mcp_route;
pub mod server;

use std::sync::Arc;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::iso_from_ms;
use crate::domain::{Call, Domain, Registry};
use crate::domains::system::Empty;
use crate::runtime::Runtime;

pub use auth::{WebAuth, WebSession};
pub use confirm::{ConfirmAsk, ConfirmState, WebConfirm, canonical_json};
pub use listen::listen;
pub use server::{WebDeps, WebPorts, cookie_name, start_web};

#[derive(Debug)]
pub struct Web {
    pub auth: Arc<WebAuth>,
    pub confirm: Arc<WebConfirm>,
}

impl Web {
    #[must_use]
    pub fn new(rt: &Runtime) -> Self {
        Self {
            auth: Arc::new(WebAuth::new(
                rt.config.home.join("web-sessions.json"),
                rt.clock.clone(),
            )),
            confirm: Arc::new(WebConfirm::new(rt.clock.clone())),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    url: String,
    expires_at: String,
}

#[derive(Debug, Serialize)]
struct Sessions {
    items: Vec<WebSession>,
}

#[derive(Debug, Serialize)]
struct Revoked {
    revoked: usize,
}

#[derive(Debug, Deserialize)]
struct ConfirmStart {
    method: String,
    #[serde(default)]
    params: Value,
    title: String,
    body: String,
    action: String,
    /// The host the page was opened on: the session cookie is sent only to the same host name.
    #[serde(default)]
    host: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    id: String,
    url: String,
    expires_at: String,
}

#[derive(Debug, Deserialize)]
struct ConfirmStatus {
    id: String,
}

#[derive(Debug, Serialize)]
struct StateOut {
    state: ConfirmState,
}

impl Domain for Web {
    fn name(&self) -> &'static str {
        "web"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let web = Arc::clone(&self);
        reg.sync("web.login", move |_: Empty, call: &Call| {
            let port = call.rt.web_ports().map(|p| p.port).ok_or_else(|| {
                CaptainError::new(
                    ErrorCode::DaemonUnavailable,
                    "the browser version is not running",
                )
                .with_hint("its port may be taken or CAPTAIN_WEB_PORT=off; see the daemon log")
            })?;
            let (code, expires) = web.auth.mint_code();
            Ok(Login {
                url: format!("http://127.0.0.1:{port}/auth?code={code}"),
                expires_at: iso_from_ms(expires),
            })
        })?;
        let web = Arc::clone(&self);
        reg.sync("web.sessions", move |_: Empty, _: &Call| {
            Ok(Sessions {
                items: web.auth.list(),
            })
        })?;
        let web = Arc::clone(&self);
        reg.sync("web.logout", move |_: Empty, _: &Call| {
            Ok(Revoked {
                revoked: web.auth.revoke_all(),
            })
        })?;
        let web = Arc::clone(&self);
        reg.sync("web.confirmStart", move |p: ConfirmStart, call: &Call| {
            let port = call
                .rt
                .web_ports()
                .and_then(|p| p.confirm_port)
                .ok_or_else(|| {
                    CaptainError::new(
                        ErrorCode::DaemonUnavailable,
                        "the confirm page is not running",
                    )
                    .with_hint("use `capi … --yes`; see the daemon log")
                })?;
            // The snapshot allows only these two; anything else never reaches here.
            let host = p.host.unwrap_or_else(|| "127.0.0.1".into());
            let (id, expires) = web.confirm.start(ConfirmAsk {
                method: p.method,
                params: p.params,
                title: p.title,
                body: p.body,
                action: p.action,
            });
            Ok(Started {
                url: format!("http://{host}:{port}/confirm/{id}"),
                id,
                expires_at: iso_from_ms(expires),
            })
        })?;
        let web = self;
        reg.sync("web.confirmStatus", move |p: ConfirmStatus, _: &Call| {
            Ok(StateOut {
                state: web.confirm.status(&p.id),
            })
        })
    }
}
