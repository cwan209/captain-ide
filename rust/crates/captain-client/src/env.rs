//! Where captaind lives and who this process is, from the environment, picked
//! as the daemon picks them (captain-daemon `config.rs`).

use std::collections::HashMap;
use std::path::PathBuf;

use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use serde_json::{Value, json};

/// `CAPTAIN_BUILD_HASH` when this binary was compiled (scripts/release/build-rust.ts sets it), so an
/// installed `capi` knows its build without a wrapper script.
pub const COMPILED_BUILD_HASH: &str = match option_env!("CAPTAIN_BUILD_HASH") {
    Some(h) => h,
    None => "dev",
};

/// A snapshot of the environment variables. Tests build one by hand.
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: HashMap<String, String>,
}

impl Env {
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            vars: std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
        }
    }

    #[must_use]
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        }
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    #[must_use]
    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.vars.insert(key.to_owned(), value.to_owned());
        self
    }

    fn home_dir(&self) -> PathBuf {
        self.get("HOME")
            .map_or_else(|| PathBuf::from("/"), PathBuf::from)
    }

    /// `$CAPTAIN_HOME`, else `~/.captain`, or `~/.captain-dev` with `CAPTAIN_DEV=1`. Empty counts as
    /// not set, as in install.sh: it meant the current directory (exploratory I59, 12/23).
    #[must_use]
    pub fn captain_home(&self) -> PathBuf {
        if let Some(h) = self.get("CAPTAIN_HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(h);
        }
        let dir = if self.get("CAPTAIN_DEV") == Some("1") {
            ".captain-dev"
        } else {
            ".captain"
        };
        self.home_dir().join(dir)
    }

    #[must_use]
    pub fn socket_path(&self) -> PathBuf {
        self.captain_home().join("captaind.sock")
    }

    /// Same build as the daemon (TECH_DESIGN §7.7): the environment's `CAPTAIN_BUILD_HASH` (tests),
    /// else the one compiled in by the release build, else `dev`.
    #[must_use]
    pub fn build_hash(&self) -> String {
        self.get("CAPTAIN_BUILD_HASH")
            .unwrap_or(COMPILED_BUILD_HASH)
            .to_owned()
    }

    /// Who this process is (§10.4). A run's token wins: an agent must never fall back to another
    /// identity. No run token and no user key: no credential, so the daemon treats it as external.
    pub fn credential(&self) -> Result<Option<Credential>, CaptainError> {
        let run_id = self.get("CAPTAIN_RUN_ID");
        let token = self.get("CAPTAIN_RUN_TOKEN");
        if run_id.is_some() || token.is_some() {
            return match (run_id.map(|r| Id::parse_kind(r, IdKind::Run)), token) {
                (Some(Ok(run_id)), Some(token)) if token.chars().count() >= 16 => {
                    Ok(Some(Credential::Run {
                        run_id: run_id.as_str().to_owned(),
                        token: token.to_owned(),
                    }))
                }
                _ => Err(CaptainError::new(
                    ErrorCode::Forbidden,
                    "CAPTAIN_RUN_ID / CAPTAIN_RUN_TOKEN are set but incomplete or malformed",
                )
                .with_hint(
                    "this process was not started by captaind as a run; unset both to act as external (read-only)",
                )),
            };
        }
        let key = std::fs::read_to_string(self.captain_home().join("user.key")).unwrap_or_default();
        let key = key.trim();
        Ok((!key.is_empty()).then(|| Credential::User {
            key: key.to_owned(),
        }))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Run { run_id: String, token: String },
    User { key: String },
}

// Secrets stay out of logs and panics.
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Run { run_id, .. } => write!(f, "Credential::Run({run_id})"),
            Self::User { .. } => f.write_str("Credential::User"),
        }
    }
}

impl Credential {
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            Self::Run { run_id, token } => json!({"kind": "run", "runId": run_id, "token": token}),
            Self::User { key } => json!({"kind": "user", "key": key}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_follows_the_daemon_rules() {
        let e = Env::from_pairs([("HOME", "/u")]);
        assert_eq!(e.captain_home(), PathBuf::from("/u/.captain"));
        assert_eq!(
            e.clone().with("CAPTAIN_DEV", "1").captain_home(),
            PathBuf::from("/u/.captain-dev")
        );
        assert_eq!(
            e.clone().with("CAPTAIN_HOME", "").captain_home(),
            PathBuf::from("/u/.captain")
        );
        assert_eq!(
            e.with("CAPTAIN_HOME", "/x").socket_path(),
            PathBuf::from("/x/captaind.sock")
        );
    }

    #[test]
    fn a_half_set_run_identity_is_refused_not_downgraded() {
        let e = Env::from_pairs([("CAPTAIN_RUN_ID", "r_1"), ("CAPTAIN_HOME", "/nonexistent")]);
        assert_eq!(e.credential().unwrap_err().code(), ErrorCode::Forbidden);
        let ok = Env::from_pairs([
            ("CAPTAIN_RUN_ID", "r_0123456789abcdef0123456789abcdef"),
            ("CAPTAIN_RUN_TOKEN", "tttttttttttttttttttt"),
        ]);
        assert!(matches!(ok.credential(), Ok(Some(Credential::Run { .. }))));
        let none = Env::from_pairs([("CAPTAIN_HOME", "/nonexistent")]);
        assert_eq!(none.credential().unwrap(), None);
    }
}
