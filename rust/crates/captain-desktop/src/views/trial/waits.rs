//! How long each version waited for the person. That is not the model's time: with two questions
//! open, the version answered first looked like the faster one (Mac mini 12/23). Platform-free.

use serde::Deserialize;
use serde_json::Value;

use super::model::parse;
use crate::store::model::unix_seconds;

/// A row of `ask.list`: a question of a worker and when it was answered.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Wait {
    pub run_id: Option<String>,
    pub state: String,
    pub created_at: String,
    pub answered_at: Option<String>,
}

#[must_use]
pub fn waits(v: &Value) -> Vec<Wait> {
    v.get("items")
        .and_then(|i| parse::<Vec<Wait>>(i).ok())
        .unwrap_or_default()
}

/// The seconds `run` waited up to `now`; questions open at the same time count once.
#[must_use]
pub fn waited(all: &[Wait], run: Option<&str>, now: i64) -> i64 {
    let mut spans: Vec<(i64, i64)> = all
        .iter()
        .filter(|w| run.is_some() && w.run_id.as_deref() == run)
        .filter_map(|w| {
            let end = match w.answered_at.as_deref() {
                Some(at) => unix_seconds(at)?,
                None if w.state == "open" => now,
                None => return None,
            };
            Some((unix_seconds(&w.created_at)?, end))
        })
        .collect();
    spans.sort_unstable();
    let (mut total, mut upto) = (0, i64::MIN);
    for (from, to) in spans {
        total += (to - from.max(upto)).max(0);
        upto = upto.max(to);
    }
    total
}
