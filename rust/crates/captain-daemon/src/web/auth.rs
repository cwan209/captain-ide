//! Browser sign-in (TECH_DESIGN §22.6), ported from packages/daemon/src/server/web/auth.ts:
//! `capi open` (user only) mints a 256-bit one-time code, valid 60 s, used once; redeeming it gives
//! a session token in an `HttpOnly` cookie. Only hashes are kept, in a 0600 file, so sessions survive
//! a daemon restart and a leaked file signs no one in.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use tokio_util::sync::CancellationToken;

use crate::clock::{Clock, iso_from_ms};

const CODE_TTL_MS: i64 = 60_000;
const SESSION_TTL_MS: i64 = 30 * 24 * 3_600_000;
/// lastSeenAt is written at most this often: every WebSocket would otherwise rewrite the file.
const TOUCH_EVERY_MS: i64 = 3_600_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    hash: String,
    created_at: i64,
    last_seen_at: i64,
    expires_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredFile {
    sessions: Vec<Stored>,
}

/// One signed-in browser, as `web.sessions` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSession {
    /// First characters of the session's hash: enough to tell sessions apart, useless to an attacker.
    pub id: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
}

#[derive(Debug)]
struct Inner {
    codes: HashMap<String, i64>,
    sessions: Vec<Stored>,
    /// Cancelled by `revoke_all`; every open browser socket watches the current one.
    revoked: CancellationToken,
}

#[derive(Debug)]
pub struct WebAuth {
    path: PathBuf,
    clock: Clock,
    inner: Mutex<Inner>,
}

pub(crate) fn sha256_hex(s: &str) -> String {
    use std::fmt::Write as _;
    Sha256::digest(s.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// A fresh random token: `bytes` random bytes, base64url without padding.
pub(crate) fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

impl WebAuth {
    /// Loads `web-sessions.json`; a missing or unreadable file means nobody is signed in.
    #[must_use]
    pub fn new(path: PathBuf, clock: Clock) -> Self {
        let sessions = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<StoredFile>(&b).ok())
            .map(|f| f.sessions)
            .unwrap_or_default();
        Self {
            path,
            clock,
            inner: Mutex::new(Inner {
                codes: HashMap::new(),
                sessions,
                revoked: CancellationToken::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A fresh one-time code. Older unused codes stay valid until they expire.
    pub fn mint_code(&self) -> (String, i64) {
        let mut inner = self.lock();
        self.prune(&mut inner);
        let code = random_token(32);
        let expires = self.clock.now_ms() + CODE_TTL_MS;
        inner.codes.insert(sha256_hex(&code), expires);
        (code, expires)
    }

    /// Code → session token. A code works once, even if the first try loses the race.
    pub fn redeem(&self, code: &str) -> Option<String> {
        let mut inner = self.lock();
        let exp = inner.codes.remove(&sha256_hex(code))?;
        let now = self.clock.now_ms();
        if exp < now {
            return None;
        }
        let session = random_token(32);
        inner.sessions.push(Stored {
            hash: sha256_hex(&session),
            created_at: now,
            last_seen_at: now,
            expires_at: now + SESSION_TTL_MS,
        });
        self.save(&inner);
        Some(session)
    }

    /// Is this cookie value a live session?
    pub fn verify(&self, session: Option<&str>) -> bool {
        let Some(session) = session.filter(|s| !s.is_empty()) else {
            return false;
        };
        let h = sha256_hex(session);
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        // Compare against every entry so the time taken says nothing about which one matched.
        let mut found = None;
        for (i, s) in inner.sessions.iter().enumerate() {
            if same(&s.hash, &h) {
                found = Some(i);
            }
        }
        let Some(s) = found.and_then(|i| inner.sessions.get_mut(i)) else {
            return false;
        };
        if s.expires_at < now {
            return false;
        }
        if now.saturating_sub(s.last_seen_at) > TOUCH_EVERY_MS {
            s.last_seen_at = now;
            self.save(&inner);
        }
        true
    }

    pub fn list(&self) -> Vec<WebSession> {
        let mut inner = self.lock();
        self.prune(&mut inner);
        inner
            .sessions
            .iter()
            .map(|s| WebSession {
                id: s.hash.chars().take(8).collect(),
                created_at: iso_from_ms(s.created_at),
                last_seen_at: iso_from_ms(s.last_seen_at),
                expires_at: iso_from_ms(s.expires_at),
            })
            .collect()
    }

    /// Sign everyone out; open browser sockets close at once.
    pub fn revoke_all(&self) -> usize {
        let mut inner = self.lock();
        let n = inner.sessions.len();
        inner.sessions.clear();
        inner.codes.clear();
        self.save(&inner);
        let old = std::mem::replace(&mut inner.revoked, CancellationToken::new());
        old.cancel();
        n
    }

    /// Cancelled at the next `revoke_all`.
    pub fn revoked(&self) -> CancellationToken {
        self.lock().revoked.clone()
    }

    fn prune(&self, inner: &mut Inner) {
        let now = self.clock.now_ms();
        inner.codes.retain(|_, exp| *exp >= now);
        let before = inner.sessions.len();
        inner.sessions.retain(|s| s.expires_at >= now);
        if inner.sessions.len() != before {
            self.save(inner);
        }
    }

    fn save(&self, inner: &Inner) {
        let file = StoredFile {
            sessions: inner.sessions.clone(),
        };
        if let Err(e) = write_private(&self.path, &file) {
            // Sessions still work until the daemon restarts; only persistence is lost.
            tracing::warn!(error = %e, path = %self.path.display(), "could not save web sessions");
        }
    }
}

fn write_private(path: &std::path::Path, file: &StoredFile) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut body = serde_json::to_vec(file).map_err(std::io::Error::other)?;
    body.push(b'\n');
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&body)?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(dir: &tempfile::TempDir, clock: Clock) -> WebAuth {
        WebAuth::new(dir.path().join("web-sessions.json"), clock)
    }

    #[test]
    fn code_works_once_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Clock::fixed(1_000_000);
        let a = auth(&dir, clock.clone());
        let (code, exp) = a.mint_code();
        assert_eq!(exp, 1_060_000);
        let s = a.redeem(&code).unwrap();
        assert!(a.redeem(&code).is_none());
        assert!(a.verify(Some(&s)));
        assert!(!a.verify(Some("nope")));
        assert!(!a.verify(None));

        let (late, _) = a.mint_code();
        clock.advance(60_001);
        assert!(a.redeem(&late).is_none());
    }

    #[test]
    fn sessions_survive_restart_and_revoke_closes() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Clock::fixed(5_000);
        let a = auth(&dir, clock.clone());
        let (code, _) = a.mint_code();
        let s = a.redeem(&code).unwrap();
        let raw = std::fs::read_to_string(dir.path().join("web-sessions.json")).unwrap();
        assert!(!raw.contains(&s), "only hashes are stored");
        let meta = std::fs::metadata(dir.path().join("web-sessions.json")).unwrap();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777,
            0o600
        );

        let b = auth(&dir, clock.clone());
        assert!(b.verify(Some(&s)));
        assert_eq!(b.list().len(), 1);
        let watch = b.revoked();
        assert_eq!(b.revoke_all(), 1);
        assert!(watch.is_cancelled());
        assert!(!b.revoked().is_cancelled());
        assert!(!b.verify(Some(&s)));

        let c = auth(&dir, clock.clone());
        let (code, _) = c.mint_code();
        let s = c.redeem(&code).unwrap();
        clock.advance(SESSION_TTL_MS + 1);
        assert!(!c.verify(Some(&s)));
        assert!(c.list().is_empty());
    }
}
