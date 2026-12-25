//! `task.improve` (1.76.0): counts, asks, and keeps the answer, so that it can be looked at again
//! without paying for it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use captain_core::Task;
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::super::super::lessons::asking::{Asked, ask};
use super::super::hints::Lang;
use super::super::{Report, off_thread};
use super::judge::{Improvement, SYSTEM, points, prompt};
use crate::clock::iso_from_ms;

const MAX_COST_USD: f64 = 1.0;
const WITHIN: Duration = Duration::from_secs(240);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImproveParams {
    pub id: String,
    pub lang: Option<String>,
    pub saved: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalledBack {
    pub times: u64,
    pub closed_by_themselves: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Improvements {
    pub generated_at: String,
    pub tasks: Vec<Seen>,
    pub called_back: CalledBack,
    pub points: Vec<Improvement>,
    pub cost_usd: f64,
}

#[derive(Debug, Serialize)]
pub struct Improve {
    pub improvements: Option<Improvements>,
}

/// A file name for a repository, the same each time.
fn file_name(top: &Task) -> String {
    let name = match (&top.repo, top.no_repo) {
        (Some(r), _) => format!("repo {r}"),
        (None, true) => "no repo".into(),
        (None, false) => "workspace".into(),
    };
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "_{b:02x}");
        }
    }
    out.truncate(200);
    out + ".json"
}

impl Report {
    fn kept_improvements(&self, top: &Task) -> (PathBuf, Option<Improvements>) {
        let file = self
            .rt
            .config
            .home
            .join("improvements")
            .join(file_name(top));
        let kept = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        (file, kept)
    }

    pub async fn improve(self: Arc<Self>, p: ImproveParams) -> Result<Improve, CaptainError> {
        let top = self.top_of(&p.id)?;
        if p.saved == Some(true) {
            let (_, improvements) = self.kept_improvements(&top);
            return Ok(Improve { improvements });
        }
        let asked_at = self.rt.clock.now_iso();
        // One at a time. Asked twice, by an impatient second click, the first answer serves both.
        let _one = self.improving.lock().await;
        let (file, kept) = self.kept_improvements(&top);
        if let Some(kept) = kept.filter(|k| k.generated_at > asked_at) {
            return Ok(Improve {
                improvements: Some(kept),
            });
        }
        let (me, id) = (Arc::clone(&self), top.id.clone());
        let facts = off_thread(move || me.facts(&id)).await?;
        let (found, cost_usd) = if facts.tasks.is_empty() {
            (Vec::new(), 0.0)
        } else {
            let lang = Lang::parse(p.lang.as_deref());
            let asked = Asked {
                system: SYSTEM,
                prompt: prompt(&facts, lang),
                model: self
                    .rt
                    .config
                    .var("CAPTAIN_IMPROVE_MODEL")
                    .unwrap_or("opus"),
                max_cost_usd: MAX_COST_USD,
                within: WITHIN,
            };
            let answer = ask(&self.rt, asked).await.map_err(|no| {
                CaptainError::new(
                    ErrorCode::Internal,
                    format!("the model gave no answer: {}", no.why),
                )
                .with_hint("try again; `capi doctor` shows whether Claude works here")
            })?;
            (
                points(&answer.text, &facts, lang)?,
                answer.cost_usd.unwrap_or(0.0),
            )
        };
        let improvements = Improvements {
            generated_at: iso_from_ms(self.rt.clock.now_ms()),
            tasks: facts
                .tasks
                .into_iter()
                .map(|(id, title)| Seen { id, title })
                .collect(),
            called_back: CalledBack {
                times: facts.called_back,
                closed_by_themselves: facts.closed_by_themselves,
            },
            points: found,
            cost_usd,
        };
        if let Err(err) = keep(&file, &improvements) {
            tracing::warn!(file = %file.display(), error = %err, "could not keep the improvements");
        }
        Ok(Improve {
            improvements: Some(improvements),
        })
    }
}

fn keep(file: &std::path::Path, v: &Improvements) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string(v)?)?;
    std::fs::rename(&tmp, file)
}
