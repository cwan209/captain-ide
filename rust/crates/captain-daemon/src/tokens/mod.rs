//! External tokens (TECH_DESIGN §22.3): what the person issues to an outside client, such as the
//! MCP server, with `capi token create`. A token identifies the client as `token:<id>`; with
//! `writes` it may change tasks and runs in one subtree (or everywhere) until it expires. Only
//! hashes are kept, in a 0600 file, so a leaked file authenticates no one.

mod domain;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use captain_protocol::{Id, IdKind};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

use crate::clock::{Clock, iso_from_ms};
use crate::files::keep_json;

pub use domain::Tokens;

/// `lastUsedAt` is written at most this often: every MCP call would otherwise rewrite the file.
const TOUCH_EVERY_MS: i64 = 600_000;

fn sha256_hex(s: &str) -> String {
    use std::fmt::Write as _;
    Sha256::digest(s.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// A fresh random token: `bytes` random bytes, base64url without padding.
fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    label: String,
    scope: Option<String>,
    writes: bool,
    hash: String,
    created_at: i64,
    expires_at: i64,
    last_used_at: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredFile {
    tokens: Vec<Stored>,
}

/// A token as `token.list` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalToken {
    pub id: String,
    pub label: String,
    pub scope: Option<String>,
    pub writes: bool,
    pub created_at: String,
    pub expires_at: String,
    pub last_used_at: Option<String>,
}

/// What a verified token allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    /// `None` with `writes`: every task.
    pub scope: Option<String>,
    pub writes: bool,
}

/// What `create` is asked for.
#[derive(Debug, Clone)]
pub struct NewToken {
    pub label: String,
    pub scope: Option<String>,
    pub writes: bool,
    pub ttl_ms: i64,
}

#[derive(Debug)]
pub struct ExternalTokens {
    path: PathBuf,
    clock: Clock,
    /// Loaded on first use: a runtime built for a unit test touches no file.
    inner: Mutex<Option<Vec<Stored>>>,
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

impl Stored {
    fn view(&self) -> ExternalToken {
        ExternalToken {
            id: self.id.clone(),
            label: self.label.clone(),
            scope: self.scope.clone(),
            writes: self.writes,
            created_at: iso_from_ms(self.created_at),
            expires_at: iso_from_ms(self.expires_at),
            last_used_at: self.last_used_at.map(iso_from_ms),
        }
    }
}

impl ExternalTokens {
    #[must_use]
    pub fn new(path: PathBuf, clock: Clock) -> Self {
        Self {
            path,
            clock,
            inner: Mutex::new(None),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Vec<Stored>) -> (T, bool)) -> T {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tokens = guard.get_or_insert_with(|| {
            std::fs::read(&self.path)
                .ok()
                .and_then(|b| serde_json::from_slice::<StoredFile>(&b).ok())
                .map(|f| f.tokens)
                .unwrap_or_default()
        });
        let now = self.clock.now_ms();
        let before = tokens.len();
        tokens.retain(|t| t.expires_at > now);
        let (out, changed) = f(tokens);
        if changed || tokens.len() != before {
            self.save(tokens);
        }
        out
    }

    /// A new token and its bearer value `<id>.<secret>`, shown this once.
    pub fn create(&self, new: NewToken) -> (ExternalToken, String) {
        let now = self.clock.now_ms();
        let id = Id::new(IdKind::Token).as_str().to_owned();
        let secret = random_token(32);
        let stored = Stored {
            id: id.clone(),
            label: new.label,
            scope: new.scope,
            writes: new.writes,
            hash: sha256_hex(&secret),
            created_at: now,
            expires_at: now.saturating_add(new.ttl_ms),
            last_used_at: None,
        };
        let view = stored.view();
        self.with(|tokens| {
            tokens.push(stored);
            ((), true)
        });
        (view, format!("{id}.{secret}"))
    }

    #[must_use]
    pub fn list(&self) -> Vec<ExternalToken> {
        self.with(|tokens| (tokens.iter().map(Stored::view).collect(), false))
    }

    /// By full id, or a unique prefix or suffix of it. `None`: no single token matches.
    #[must_use]
    pub fn resolve(&self, id_ref: &str) -> Option<String> {
        self.with(|tokens| {
            let tail = id_ref.strip_prefix("tk_").unwrap_or(id_ref);
            let hits: Vec<&Stored> = tokens
                .iter()
                .filter(|t| {
                    let hex = t.id.strip_prefix("tk_").unwrap_or(&t.id);
                    t.id == id_ref || hex.starts_with(tail) || hex.ends_with(tail)
                })
                .collect();
            let out = match hits.as_slice() {
                [one] => Some(one.id.clone()),
                _ => None,
            };
            (out, false)
        })
    }

    pub fn revoke(&self, id: &str) -> bool {
        self.with(|tokens| {
            let before = tokens.len();
            tokens.retain(|t| t.id != id);
            let gone = tokens.len() != before;
            (gone, gone)
        })
    }

    /// A live token's grant, if `secret` is its secret.
    pub fn verify(&self, id: &str, secret: &str) -> Option<Grant> {
        let hash = sha256_hex(secret);
        let now = self.clock.now_ms();
        self.with(|tokens| {
            let Some(t) = tokens
                .iter_mut()
                .find(|t| t.id == id)
                .filter(|t| same(&t.hash, &hash))
            else {
                return (None, false);
            };
            let touch = t
                .last_used_at
                .is_none_or(|at| now.saturating_sub(at) > TOUCH_EVERY_MS);
            if touch {
                t.last_used_at = Some(now);
            }
            let grant = Grant {
                id: t.id.clone(),
                scope: t.scope.clone(),
                writes: t.writes,
            };
            (Some(grant), touch)
        })
    }

    /// Neither revoked nor expired.
    pub fn is_live(&self, id: &str) -> bool {
        self.with(|tokens| (tokens.iter().any(|t| t.id == id), false))
    }

    /// An HTTP `Authorization: Bearer <id>.<secret>` value.
    pub fn verify_bearer(&self, bearer: &str) -> Option<Grant> {
        let (id, secret) = bearer.split_once('.')?;
        self.verify(id, secret)
    }

    fn save(&self, tokens: &[Stored]) {
        let file = StoredFile {
            tokens: tokens.to_vec(),
        };
        if let Err(e) = keep_json(&self.path, &file, true) {
            // Right in this daemon at once; `keep` makes up for the file, or a restart would bring a
            // revoked token back and lose a new one (exploratory round 122, 12/24).
            tracing::warn!(error = %e, path = %self.path.display(), "could not save external tokens");
        }
    }
}
