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
    if matches!(req, Req::Start { .. } | Req::Pick { .. } | Req::Stop { .. }) {
        s.busy = None;
    }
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
        Req::Presets => s.presets_in(result.ok().and_then(|v| parse::<Presets>(&v).ok())),
        Req::Stats => {
            if let Some(st) = result.ok().and_then(|v| parse::<Stats>(&v).ok()) {
                s.stats = Some(st);
            }
            Vec::new()
        }
        Req::Estimate { .. } => {
            s.estimated(result);
            Vec::new()
        }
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
        Req::Pick { .. } | Req::Stop { .. } => match result {
            Ok(v) => {
                s.notice = Some(Notice::Info(if matches!(req, Req::Stop { .. }) {
                    t!("评测停了", "Eval stopped").into()
                } else {
                    if let Req::Pick {
                        trial,
                        variant,
                        reason,
                    } = req
                    {
                        s.picked(trial, *variant, reason);
                    }
                    let branch = v.get("branch").and_then(Value::as_str).unwrap_or("");
                    tf!(
                        "选好了：任务现在用 {branch}，其他变体的文件已清理",
                        "Picked: the task now uses {branch}; the other variants' worktrees were cleaned up"
                    )
                }));
                s.after_write()
            }
            Err(e) => {
                // Opens again with the reason still in it, unless the tab has moved on.
                if let Req::Pick { trial, variant, .. } = req
                    && s.picking.is_none()
                    && s.shown.as_ref().is_some_and(|t| t.trial == *trial)
                {
                    s.start_pick(*variant);
                }
                s.notice = Some(Notice::Error(crate::views::problem::reason(&e)));
                Vec::new()
            }
        },
        Req::Diff { a, b, path, .. } => diff(s, *a, *b, path.as_deref(), result),
    }
}

fn diff(
    state: &mut TrialState,
    va: u32,
    vb: Option<u32>,
    path: Option<&str>,
    result: Result<Value, CaptainError>,
) -> Vec<Req> {
    let trial = state.shown.as_ref().map(|t| t.trial.clone());
    // An answer for a diff the person already closed or replaced.
    let Some(d) = state.diff.as_mut().filter(|d| d.a == va && d.b == vb) else {
        return Vec::new();
    };
    match (path, result) {
        (Some(p), r) => {
            d.part(p, r.as_ref().map_err(crate::views::problem::reason));
            Vec::new()
        }
        (None, Ok(v)) => {
            d.pending = 0;
            let Some(trial) = trial else {
                return Vec::new();
            };
            d.listed(&v)
                .into_iter()
                .map(|p| Req::Diff {
                    trial: trial.clone(),
                    a: va,
                    b: vb,
                    path: Some(p),
                })
                .collect()
        }
        (None, Err(e)) => {
            state.diff = None;
            state.notice = Some(Notice::Error(tf!(
                "看不了 diff：{}",
                "Cannot show the diff: {}",
                crate::views::problem::reason(&e)
            )));
            Vec::new()
        }
    }
}
