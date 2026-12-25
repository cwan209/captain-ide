//! Starting a panel of verifiers.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;

use super::super::in_flight::Saved;
use super::died::{Died, Kept};
use super::{Flight, Panel, State, Verify, verifier_policy};
use crate::domain::BoxFuture;
use crate::domains::git::worktrees::TaskPlace;
use crate::run_control::StartRunRequest;

impl Panel {
    fn new(
        id: u64,
        models: Vec<String>,
        brief: String,
        before: String,
        seq: i64,
        kept: Kept,
    ) -> Self {
        Self {
            id,
            runs: Vec::new(),
            verdicts: HashMap::new(),
            silent: HashSet::new(),
            models,
            brief,
            before,
            retried: kept.retried,
            asked: kept.asked,
            pauses: kept.pauses,
            died: Died::No,
            stood_still: None,
            started: Instant::now(),
            seq,
            since: kept.since,
            worded: kept.worded,
            starting: true,
            busy: HashSet::new(),
        }
    }
}

impl Verify {
    /// Starts the panel; the ids of the verifiers that started. `judge` is the leader that takes the
    /// seat, or the verifier that goes on in its own conversation.
    pub(super) fn start_panel(
        self: &Arc<Self>,
        task_id: &str,
        models: Vec<String>,
        brief: String,
        kept: Kept,
        judge: Option<Run>,
    ) -> BoxFuture<'static, Result<Vec<String>, CaptainError>> {
        let me = Arc::clone(self);
        let task_id = task_id.to_owned();
        Box::pin(async move {
            if me.rt.archiving.over(&task_id).await && me.archived(&task_id).await? {
                me.drop_archived(&[task_id]);
                return Ok(Vec::new());
            }
            let place = me.worktrees.place(&task_id).await?;
            me.merge_finished_kids(&task_id, &place).await;
            // Before the look at the worktree: a worker that committed and ended its turn during that
            // look would have ended it before the check, and its commit would be nobody's.
            let seq = me.log_head();
            let before = me.worktrees.state_of(&place).await?;
            // The work was handed over anew while this one got ready: that check is the one to keep.
            let newer = |f: &Flight| f.since() > kept.since;
            if me.lock().in_flight.get(&task_id).is_some_and(newer) {
                return Ok(Vec::new());
            }
            let id = me.next_panel.fetch_add(1, Ordering::Relaxed);
            me.saved.set(
                &task_id,
                Saved {
                    panel: id,
                    models: models.clone(),
                    runs: Vec::new(),
                    before: Some(before.clone()),
                    since: Some(kept.since),
                    seq: Some(seq),
                    by: None,
                    worded: Some(kept.worded),
                    asked: true,
                },
            );
            me.lock().in_flight.insert(
                task_id.clone(),
                Flight::Panel(Box::new(Panel::new(
                    id,
                    models.clone(),
                    brief.clone(),
                    before,
                    seq,
                    kept,
                ))),
            );
            let effort = me.verifier_effort(&task_id)?;
            let silent = judge.clone().filter(|r| r.role == RunRole::Verifier);
            let judge = judge.filter(|r| r.role != RunRole::Verifier);
            let mut started = Vec::new();
            started.extend(me.seat_leader(&task_id, id, judge, &brief).await?);
            let panel_models: &[String] = if started.is_empty() { &models } else { &[] };
            for m in panel_models {
                let mut req =
                    StartRunRequest::new(&task_id, RunRole::Verifier, brief.clone(), m.clone());
                req.policy = Some(verifier_policy());
                req.effort.clone_from(&effort);
                match me.start_or_ask(silent.as_ref(), req).await {
                    Ok(run) => {
                        started.push(run.id.clone());
                        // Before it is saved: that waits for the disk, and until it has its seat
                        // the verifier's verdict is refused.
                        let seated = me
                            .panel_mut(&mut me.lock(), &task_id, id)
                            .map(|p| p.runs.push(run.id.clone()))
                            .is_some();
                        me.saved.add_run(&task_id, id, &run.id);
                        if !seated {
                            // The check was dropped while this one started: nobody else stops it.
                            me.stop_quietly(&run.id).await;
                            return Ok(started);
                        }
                        // One that ended before it had its seat was not heard: its check never
                        // came to an end, and nobody was told (12/23).
                        let now = me.store.query(|c| c.run_get(&run.id))?.run;
                        if now.state.is_terminal() {
                            me.on_run_changed(&now);
                        }
                    }
                    Err(err) if started.is_empty() => {
                        // Dropped while this one waited to start (the task was archived), and
                        // perhaps checked anew since: that check stays.
                        if me.panel_mut(&mut me.lock(), &task_id, id).is_none() {
                            return Ok(started);
                        }
                        me.lock().in_flight.remove(&task_id);
                        me.over(&task_id, id, true);
                        return Err(err);
                    }
                    // Verifiers already started still count; the panel is just smaller.
                    Err(err) => {
                        tracing::warn!(task = task_id, model = m, error = %err, "a cross-verifier failed to start");
                    }
                }
            }
            me.drop_withdrawn(&task_id)?;
            // One started after the text changed was not stopped with the others.
            me.stop_reworded(&task_id)?;
            // Verifiers that answered while the rest were starting are judged now.
            let last = {
                let mut st = me.lock();
                me.panel_mut(&mut st, &task_id, id).and_then(|p| {
                    p.starting = false;
                    if p.answered() {
                        p.runs.last().cloned()
                    } else {
                        None
                    }
                })
            };
            if let Some(last) = last {
                me.settle(&task_id, id, &last);
            }
            Ok(started)
        })
    }

    /// A parent is verified once its last subtask is done, while that subtask's merge into the
    /// parent's branch may still be running: the merge would move HEAD under the panel and void its
    /// verdict. Merging here first (under the same per-parent lock) means the panel judges the
    /// merged work and a late merge finds nothing left to do.
    pub(super) async fn merge_finished_kids(&self, task_id: &str, place: &TaskPlace) {
        if !matches!(place, TaskPlace::Git { .. }) {
            return;
        }
        match self.worktrees.integrate(task_id).await {
            Ok(_) => self.close_not_merged(task_id),
            Err(err) => {
                tracing::warn!(task = task_id, error = %err, "could not merge finished subtasks before verifying");
            }
        }
    }

    #[allow(clippy::unused_self)]
    pub(super) fn panel_mut<'a>(
        &self,
        st: &'a mut State,
        task_id: &str,
        id: u64,
    ) -> Option<&'a mut Panel> {
        match st.in_flight.get_mut(task_id) {
            Some(Flight::Panel(p)) if p.id == id => Some(p),
            _ => None,
        }
    }
}
