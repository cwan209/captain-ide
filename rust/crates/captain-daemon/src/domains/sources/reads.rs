//! Why GitHub gave no state for a PR at the last look. In memory only: the first poll after a
//! restart fills it again.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// How one source's last poll went.
#[derive(Debug, Default)]
struct Last {
    /// The whole poll failed.
    failed: Option<String>,
    /// PRs asked for by name that did not come back.
    missing: HashMap<String, String>,
}

#[derive(Debug, Default)]
pub struct Reads(Mutex<HashMap<String, Last>>);

impl Reads {
    pub fn failed(&self, source_id: &str, why: &str) {
        self.set(source_id, |l| l.failed = Some(why.to_owned()));
    }

    pub fn answered(&self, source_id: &str, missing: Vec<(String, String)>) {
        self.set(source_id, |l| {
            *l = Last {
                failed: None,
                missing: missing.into_iter().collect(),
            };
        });
    }

    fn set(&self, source_id: &str, f: impl FnOnce(&mut Last)) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        f(all.entry(source_id.to_owned()).or_default());
    }

    /// Why no source could read `key`: what GitHub said about this PR, else why a poll failed.
    #[must_use]
    pub fn why(&self, key: &str) -> Option<String> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.values()
            .find_map(|l| l.missing.get(key))
            .or_else(|| all.values().find_map(|l| l.failed.as_ref()))
            .cloned()
    }

    pub fn forget(&self, source_id: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(source_id);
    }
}
