//! Confirmations for destructive calls from the browser (TECH_DESIGN §22.6), ported from
//! packages/daemon/src/server/web/confirm.ts. The page asks; the person answers on a page the
//! daemon renders on a second origin, which the app's page can neither script nor frame; a "yes"
//! becomes a one-shot grant for that method with exactly those params.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;
use subtle::ConstantTimeEq as _;

use crate::clock::Clock;
use crate::web::auth::random_token;

/// How long the person has to answer the confirm page.
const ANSWER_MS: i64 = 2 * 60_000;
/// How long a "yes" waits for the call it allows. The page sends it right after polling.
const GRANT_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmState {
    Pending,
    Confirmed,
    Declined,
    Expired,
}

/// What the asking page wants confirmed.
#[derive(Debug, Clone)]
pub struct ConfirmAsk {
    pub method: String,
    pub params: Value,
    pub title: String,
    pub body: String,
    pub action: String,
}

/// What the confirm page shows.
#[derive(Debug, Clone)]
pub struct PendingAsk {
    pub ask: ConfirmAsk,
    pub token: String,
}

#[derive(Debug)]
struct Entry {
    ask: ConfirmAsk,
    /// Proves a POST came from the page the daemon rendered, not from a guessed URL.
    token: String,
    params_key: String,
    created_ms: i64,
    state: ConfirmState,
    decided_ms: Option<i64>,
    used: bool,
}

impl Entry {
    fn state(&mut self, now: i64) -> ConfirmState {
        if self.state == ConfirmState::Pending && now - self.created_ms > ANSWER_MS {
            self.state = ConfirmState::Expired;
        }
        self.state
    }
}

/// JSON with sorted keys: the same params always give the same key, whatever the field order.
/// Matches the TS `canonicalJson` (strings and numbers as `JSON.stringify` writes them).
#[must_use]
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            // JS sorts by UTF-16 code units; for keys in the BMP that equals byte order.
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            let inner: Vec<String> = entries
                .into_iter()
                .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), canonical_json(v)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        other => other.to_string(),
    }
}

#[derive(Debug)]
pub struct WebConfirm {
    clock: Clock,
    entries: Mutex<HashMap<String, Entry>>,
}

impl WebConfirm {
    #[must_use]
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new question; returns its id and when it expires (epoch ms).
    pub fn start(&self, ask: ConfirmAsk) -> (String, i64) {
        let now = self.clock.now_ms();
        let mut entries = self.lock();
        let cutoff = now - ANSWER_MS - GRANT_MS;
        entries.retain(|_, e| e.created_ms >= cutoff);
        let id = random_token(16);
        let params_key = canonical_json(&ask.params);
        entries.insert(
            id.clone(),
            Entry {
                ask,
                token: random_token(24),
                params_key,
                created_ms: now,
                state: ConfirmState::Pending,
                decided_ms: None,
                used: false,
            },
        );
        (id, now + ANSWER_MS)
    }

    /// What the confirm page shows; `None` for an unknown, answered or expired id.
    pub fn pending(&self, id: &str) -> Option<PendingAsk> {
        let now = self.clock.now_ms();
        let mut entries = self.lock();
        let e = entries.get_mut(id)?;
        (e.state(now) == ConfirmState::Pending).then(|| PendingAsk {
            ask: e.ask.clone(),
            token: e.token.clone(),
        })
    }

    pub fn status(&self, id: &str) -> ConfirmState {
        let now = self.clock.now_ms();
        self.lock()
            .get_mut(id)
            .map_or(ConfirmState::Expired, |e| e.state(now))
    }

    /// The person's answer. False when the token is wrong or the question is no longer open.
    pub fn decide(&self, id: &str, token: &str, yes: bool) -> bool {
        let now = self.clock.now_ms();
        let mut entries = self.lock();
        let Some(e) = entries.get_mut(id) else {
            return false;
        };
        if e.state(now) != ConfirmState::Pending {
            return false;
        }
        let ok =
            e.token.len() == token.len() && bool::from(e.token.as_bytes().ct_eq(token.as_bytes()));
        if !ok {
            return false;
        }
        e.state = if yes {
            ConfirmState::Confirmed
        } else {
            ConfirmState::Declined
        };
        e.decided_ms = Some(now);
        true
    }

    /// Spend a fresh "yes" for this exact call. Each yes allows one call.
    pub fn consume(&self, method: &str, params: &Value) -> bool {
        let key = canonical_json(params);
        let now = self.clock.now_ms();
        let mut entries = self.lock();
        for e in entries.values_mut() {
            if e.state == ConfirmState::Confirmed
                && !e.used
                && e.ask.method == method
                && e.params_key == key
                && e.decided_ms.is_some_and(|d| now - d <= GRANT_MS)
            {
                e.used = true;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ask(params: Value) -> ConfirmAsk {
        ConfirmAsk {
            method: "task.delete".into(),
            params,
            title: "Delete".into(),
            body: "really".into(),
            action: "Delete".into(),
        }
    }

    #[test]
    fn canonical_json_sorts_keys_like_ts() {
        assert_eq!(
            canonical_json(&json!({"b": 1, "a": [true, null, "x\"y"], "c": {"z": 1.5, "y": -2}})),
            r#"{"a":[true,null,"x\"y"],"b":1,"c":{"y":-2,"z":1.5}}"#
        );
    }

    #[test]
    fn yes_grants_one_exact_call_within_30s() {
        let clock = Clock::fixed(0);
        let c = WebConfirm::new(clock.clone());
        let (id, exp) = c.start(ask(json!({"id": "t1", "force": true})));
        assert_eq!(exp, ANSWER_MS);
        let token = c.pending(&id).unwrap().token;
        assert!(!c.decide(&id, "wrong", true));
        assert!(!c.consume("task.delete", &json!({"id": "t1", "force": true})));
        assert!(c.decide(&id, &token, true));
        assert!(!c.decide(&id, &token, false), "answered once");
        assert_eq!(c.status(&id), ConfirmState::Confirmed);
        assert!(c.pending(&id).is_none());
        assert!(!c.consume("task.delete", &json!({"id": "t2", "force": true})));
        assert!(!c.consume("task.archive", &json!({"force": true, "id": "t1"})));
        assert!(c.consume("task.delete", &json!({"force": true, "id": "t1"})));
        assert!(!c.consume("task.delete", &json!({"force": true, "id": "t1"})));

        let (id, _) = c.start(ask(json!({})));
        let token = c.pending(&id).unwrap().token;
        assert!(c.decide(&id, &token, true));
        clock.advance(GRANT_MS + 1);
        assert!(!c.consume("task.delete", &json!({})));
    }

    #[test]
    fn unanswered_expires() {
        let clock = Clock::fixed(0);
        let c = WebConfirm::new(clock.clone());
        let (id, _) = c.start(ask(json!(null)));
        clock.advance(ANSWER_MS + 1);
        assert_eq!(c.status(&id), ConfirmState::Expired);
        assert_eq!(c.status("unknown"), ConfirmState::Expired);
        let token = String::new();
        assert!(!c.decide(&id, &token, true));
    }
}
