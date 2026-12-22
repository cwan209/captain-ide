//! Who is on the other end of a connection, fixed at hello (TECH_DESIGN §10.4), and the user key
//! that proves a caller is the person (§20.3).

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode, Role};

use crate::tokens::{ExternalTokens, Grant};
use rand::RngCore;
use serde::Deserialize;
use subtle::ConstantTimeEq;

/// The agent run a caller speaks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerRun {
    pub id: String,
    pub role: Role,
    /// `None` for Captain's own runs, which belong to no task.
    pub task_id: Option<String>,
    /// A trial variant's run (§21.2): it may only read and report, never change its task.
    pub trial_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// Written into events: `user`, `captain`, `external`, `system` or `run:<id>`.
    pub actor: String,
    pub kind: Role,
    pub run: Option<CallerRun>,
    /// An external caller's token (§22.3): what it may change. `None` for everyone else and for
    /// an external caller without one, which is read-only.
    pub token: Option<Grant>,
}

impl Caller {
    #[must_use]
    pub fn user() -> Self {
        Self {
            actor: "user".into(),
            kind: Role::User,
            run: None,
            token: None,
        }
    }

    #[must_use]
    pub fn external() -> Self {
        Self {
            actor: "external".into(),
            kind: Role::External,
            run: None,
            token: None,
        }
    }

    /// An outside client that showed an external token.
    #[must_use]
    pub fn of_token(grant: Grant) -> Self {
        Self {
            actor: format!("token:{}", grant.id),
            kind: Role::External,
            run: None,
            token: Some(grant),
        }
    }

    #[must_use]
    pub fn of_run(run: CallerRun) -> Self {
        let actor = if run.role == Role::Captain {
            "captain".to_owned()
        } else {
            format!("run:{}", run.id)
        };
        Self {
            actor,
            kind: run.role,
            run: Some(run),
            token: None,
        }
    }
}

/// The hello's `credential`, already checked against the frame schema.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Credential {
    User {
        key: String,
    },
    #[serde(rename_all = "camelCase")]
    Run {
        run_id: String,
        token: String,
    },
    Token {
        id: String,
        secret: String,
    },
}

/// Checks a run's token. Implemented by the runs domain: only a live run's token counts.
pub trait RunTokens: Send + Sync {
    fn verify(&self, run_id: &str, token: &str) -> Option<CallerRun>;
    /// Whether a run verified before may still act: not once it ended.
    fn may_act(&self, run_id: &str) -> bool;
}

#[derive(Clone)]
pub struct UserKey(Vec<u8>);

impl std::fmt::Debug for UserKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UserKey(..)")
    }
}

impl UserKey {
    #[must_use]
    pub fn from_secret(key: &str) -> Self {
        Self(key.as_bytes().to_vec())
    }

    /// `~/.captain/user.key`: whoever can read it is the user. Created on first start, 0600; a
    /// key shorter than 32 characters is replaced.
    pub fn load_or_create(path: &Path) -> Result<Self, CaptainError> {
        let io = |what: &str, e: std::io::Error| {
            CaptainError::new(
                ErrorCode::Internal,
                format!("{what} {}: {e}", path.display()),
            )
        };
        if let Ok(text) = std::fs::read_to_string(path) {
            let key = text.trim();
            if key.len() >= 32 {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                    .map_err(|e| io("chmod", e))?;
                return Ok(Self::from_secret(key));
            }
        }
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let key: String = raw.iter().fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| io("write", e))?;
        f.write_all(format!("{key}\n").as_bytes())
            .map_err(|e| io("write", e))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| io("chmod", e))?;
        Ok(Self::from_secret(&key))
    }

    fn matches(&self, given: &str) -> bool {
        let given = given.as_bytes();
        given.len() == self.0.len() && bool::from(given.ct_eq(&self.0))
    }
}

pub fn identify(
    cred: Option<&Credential>,
    user_key: &UserKey,
    runs: &dyn RunTokens,
    tokens: &ExternalTokens,
) -> Result<Caller, CaptainError> {
    match cred {
        None => Ok(Caller::external()),
        Some(Credential::User { key }) => {
            if user_key.matches(key) {
                Ok(Caller::user())
            } else {
                Err(CaptainError::new(
                    ErrorCode::Forbidden,
                    "user key does not match",
                ))
            }
        }
        Some(Credential::Run { run_id, token }) => runs
            .verify(run_id, token)
            .map(Caller::of_run)
            .ok_or_else(|| {
                CaptainError::new(
                    ErrorCode::Forbidden,
                    "run token is not valid for a live run",
                )
            }),
        Some(Credential::Token { id, secret }) => tokens
            .verify(id, secret)
            .map(Caller::of_token)
            .ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "token is revoked, expired or wrong")
                    .with_hint("the person can issue a new one: capi token create")
            }),
    }
}

/// A connection outlives the credential it said hello with: checked again for every request, so a
/// revoked or expired token and an ended run lose what they had at once.
pub fn still_valid(
    caller: &Caller,
    runs: &dyn RunTokens,
    tokens: &ExternalTokens,
) -> Result<(), CaptainError> {
    if caller.run.as_ref().is_some_and(|r| !runs.may_act(&r.id)) {
        return Err(CaptainError::new(
            ErrorCode::Forbidden,
            "this run has ended",
        ));
    }
    if caller
        .token
        .as_ref()
        .is_some_and(|t| !tokens.is_live(&t.id))
    {
        return Err(
            CaptainError::new(ErrorCode::Forbidden, "token is revoked or expired")
                .with_hint("the person can issue a new one: capi token create"),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct OneRun;
    impl RunTokens for OneRun {
        fn verify(&self, run_id: &str, token: &str) -> Option<CallerRun> {
            (token == "good-token-123456").then(|| CallerRun {
                id: run_id.to_owned(),
                role: Role::Worker,
                task_id: Some("t_1".into()),
                trial_id: None,
            })
        }
        fn may_act(&self, run_id: &str) -> bool {
            run_id == "r_1"
        }
    }

    #[test]
    fn a_credential_stops_counting_once_it_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let now = crate::clock::Clock::fixed(0);
        let tokens = ExternalTokens::new(dir.path().join("t.json"), now.clone());
        let new = |ttl_ms| crate::tokens::NewToken {
            label: "x".into(),
            scope: None,
            writes: true,
            ttl_ms,
        };
        let caller = |id: &str| {
            Caller::of_token(Grant {
                id: id.into(),
                scope: None,
                writes: true,
            })
        };
        let ok = |c: &Caller| still_valid(c, &OneRun, &tokens).is_ok();
        let (kept, _) = tokens.create(new(60_000));
        let (short, _) = tokens.create(new(1_000));
        assert!(ok(&caller(&kept.id)) && ok(&caller(&short.id)));
        now.advance(2_000);
        assert!(ok(&caller(&kept.id)) && !ok(&caller(&short.id)));
        tokens.revoke(&kept.id);
        assert!(!ok(&caller(&kept.id)));

        let run = |id: &str| {
            Caller::of_run(CallerRun {
                id: id.into(),
                role: Role::Worker,
                task_id: None,
                trial_id: None,
            })
        };
        assert!(ok(&run("r_1")) && !ok(&run("r_ended")));
        assert!(ok(&Caller::user()) && ok(&Caller::external()));
    }

    fn no_tokens() -> ExternalTokens {
        ExternalTokens::new(
            "/nonexistent/tokens.json".into(),
            crate::clock::Clock::fixed(0),
        )
    }

    #[test]
    fn a_token_identifies_an_external_caller_and_a_bad_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = ExternalTokens::new(dir.path().join("t.json"), crate::clock::Clock::fixed(0));
        let (tok, bearer) = tokens.create(crate::tokens::NewToken {
            label: "x".into(),
            scope: None,
            writes: false,
            ttl_ms: 60_000,
        });
        let key = UserKey::from_secret("k".repeat(64).as_str());
        let secret = bearer.split_once('.').unwrap().1.to_owned();
        let good = Credential::Token {
            id: tok.id.clone(),
            secret,
        };
        let c = identify(Some(&good), &key, &OneRun, &tokens).unwrap();
        assert_eq!(c.actor, format!("token:{}", tok.id));
        assert_eq!(c.kind, Role::External);
        assert!(!c.token.unwrap().writes);
        let bad = Credential::Token {
            id: tok.id,
            secret: "wrong-secret-000000".into(),
        };
        let e = identify(Some(&bad), &key, &OneRun, &tokens).unwrap_err();
        assert_eq!(
            e.code(),
            ErrorCode::Forbidden,
            "never downgraded to plain external"
        );
    }

    #[test]
    fn identifies_each_credential() {
        let key = UserKey::from_secret("k".repeat(64).as_str());
        let user = Credential::User {
            key: "k".repeat(64),
        };
        assert_eq!(
            identify(Some(&user), &key, &OneRun, &no_tokens()).unwrap(),
            Caller::user()
        );
        let wrong = Credential::User {
            key: "x".repeat(64),
        };
        assert_eq!(
            identify(Some(&wrong), &key, &OneRun, &no_tokens())
                .unwrap_err()
                .code(),
            ErrorCode::Forbidden
        );
        let run = Credential::Run {
            run_id: "r_1".into(),
            token: "good-token-123456".into(),
        };
        let c = identify(Some(&run), &key, &OneRun, &no_tokens()).unwrap();
        assert_eq!(c.actor, "run:r_1");
        assert_eq!(c.kind, Role::Worker);
        assert_eq!(
            identify(None, &key, &OneRun, &no_tokens()).unwrap(),
            Caller::external()
        );
    }

    #[test]
    fn user_key_is_created_0600_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.key");
        let a = UserKey::load_or_create(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let b = UserKey::load_or_create(&path).unwrap();
        assert_eq!(a.0, b.0);
        assert_eq!(a.0.len(), 64);
    }
}
