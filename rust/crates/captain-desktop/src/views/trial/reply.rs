//! Routing the daemon's answers into [`TrialState`].

use captain_protocol::CaptainError;
use serde_json::Value;

use super::model::{Presets, Stats, TrialView, parse};
use super::req::Req;
use super::state::{Notice, TrialState};
use crate::{t, tf};

pub(super) fn apply(
    s: &mut TrialState,
    req: &Req,
    result: Result<Value, CaptainError>,
) -> Vec<Req> {
    match req {
        Req::List { task } => match result {
            Ok(v) => s.set_list(task, TrialState::list_of(&v)),
            Err(e) => {
                s.list_failed(crate::views::problem::reason(&e));
                Vec::new()
            }
        },
        Req::Show { .. } => match result.ok().and_then(|v| parse::<TrialView>(&v).ok()) {
            Some(t) => s.shown_in(t),
            None => Vec::new(),
        },
        Req::Runs { .. } => {
            if let Ok(v) = result {
                s.runs = super::race::runs(&v);
            }
            Vec::new()
        }
        Req::Asks { .. } => {
            if let Ok(v) = result {
                s.waits = super::waits::waits(&v);
            }
            Vec::new()
        }
        Req::Presets => s.presets_in(result.ok().and_then(|v| parse::<Presets>(&v).ok())),
        Req::Stats => {
            if let Some(st) = result.ok().and_then(|v| parse::<Stats>(&v).ok()) {
                s.stats = Some(st);
            }
            Vec::new()
        }
        Req::All => {
            if let Ok(v) = result {
                s.all_in(TrialState::list_of(&v));
            }
            Vec::new()
        }
        Req::Estimate { .. } => s.estimated(result),
        Req::Pick { trial, .. } | Req::Stop { trial } => {
            s.let_go(req);
            // The person may have moved on while it was held: that trial's news is not for here.
            if s.shown.as_ref().is_none_or(|t| t.trial != *trial) {
                return Vec::new();
            }
            s.busy = None;
            // The strip says why a held act failed; here the buttons just come back.
            if result.is_err() {
                return Vec::new();
            }
            if let Req::Pick {
                variant, reason, ..
            } = req
            {
                s.picked(trial, *variant, reason);
            }
            s.after_write()
        }
        Req::Start { .. } | Req::Work { .. } => wrote(s, req, result),
        Req::Diff {
            trial, of, path, ..
        } => {
            // An answer for a trial the tab has left.
            if s.shown.as_ref().is_none_or(|t| t.trial != *trial) {
                return Vec::new();
            }
            let result = result.as_ref().map_err(crate::views::problem::reason);
            s.compare.answered(*of, path.as_deref(), result);
            s.compare_reads()
        }
    }
}

/// The answer to something the person asked for: it says how it went.
fn wrote(s: &mut TrialState, req: &Req, result: Result<Value, CaptainError>) -> Vec<Req> {
    s.busy = None;
    match req {
        Req::Start { .. } => match result {
            Ok(v) => {
                let started = v.get("trial").is_some_and(|t| !t.is_null());
                s.notice = Some(Notice::Info(if started {
                    t!(
                        "评测开始了：每个变体在自己的文件夹里做，跑完在这里比较",
                        "Eval started: one worktree per variant; compare them here when done"
                    )
                    .into()
                } else {
                    t!(
                        "超过 agent 的预算上限：已经发了一个请求等你批",
                        "Over the agent's budget cap: a request awaits your approval"
                    )
                    .into()
                }));
                s.started()
            }
            Err(e) => {
                s.notice = Some(Notice::Error(super::launch::daemon_refusal(&e)));
                Vec::new()
            }
        },
        Req::Work { .. } => {
            s.notice = Some(match result {
                Ok(_) => Notice::Info(
                    t!(
                        "开工了，在「工作区」看它做",
                        "Started: watch it in the Work tab"
                    )
                    .into(),
                ),
                Err(e) => Notice::Error(tf!(
                    "没能开工：{}",
                    "Could not start the task: {}",
                    crate::views::problem::reason(&e)
                )),
            });
            Vec::new()
        }
        _ => Vec::new(),
    }
}
