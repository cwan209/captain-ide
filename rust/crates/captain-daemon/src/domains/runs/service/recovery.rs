//! The reaper and recovery after a daemon restart.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::SystemTime;

use captain_core::domains::tasks::LogParams;
use captain_core::{
    AskKind, AskListParams, AskState, Confidence, Run, RunRecord, RunRole, RunState, TaskIntent,
};
use futures_util::future::join_all;
use serde_json::Value;
use tokio::time::Instant;

use super::super::reaper::stuck_runs;
use crate::domains::scheduler::handover_told;
use crate::domains::scheduler::worker_handover::carried_over;
use crate::domains::tasks::decided::halted_after;
use crate::run_control::StartRunRequest;
use crate::supervisor;

use super::never_started::starts_again;
use super::quiet_resume::Later;
use super::resume_again::Again;
use super::{
    InterruptedRun, Queued, RESUME_NOTE_BACKGROUND, RESUME_NOTE_LOSSLESS, RESUME_NOTE_LOSSY,
    RecoveryReport, Runs, lock, run_trial, task_brief,
};

impl Runs {
    // ---- reaper and recovery -----------------------------------------------------------------

    /// Daemon shutdown: every run goes, but as a crash would take it (§7.5, #246).
    pub async fn stop_for_shutdown(&self) {
        // First, so that a run let out of the start queue now is not missed below.
        self.sup.close();
        lock(&self.st).shutdown_stops.extend(self.sup.active());
        self.sup.stop_all().await;
    }

    /// One reaper round (§6.3): `working` silent too long, or `starting` too long → `stuck`
    /// (guessed) and a `stuck` ask. A later hook signal moves the run on again.
    pub fn reap(&self) -> Vec<String> {
        self.end_idle_follow_ups();
        let limits = self.opts.reaper;
        let active = self
            .store
            .query(captain_core::Core::runs_active)
            .unwrap_or_default();
        let outputs: HashMap<String, i64> = lock(&self.st)
            .last_output
            .iter()
            .map(|(k, v)| (k.clone(), v.0))
            .collect();
        let now = self.rt.clock.now_ms();
        let awake = lock(&self.st)
            .awake
            .since(SystemTime::now(), Instant::now(), now);
        let stuck: Vec<RunRecord> =
            stuck_runs(&active, now, awake, limits, |id| outputs.get(id).copied())
                .into_iter()
                .cloned()
                .collect();
        let mut out = Vec::new();
        for r in stuck {
            let id = r.run.id.clone();
            if self
                .transition(
                    &id,
                    RunState::Stuck,
                    Confidence::Guessed,
                    "reaper:silent",
                    None,
                )
                .is_none()
            {
                continue;
            }
            let starting = r.run.state == RunState::Starting;
            let ms = if starting {
                limits.starting_ms
            } else {
                limits.silent_ms
            };
            let mins = (ms + 30_000) / 60_000;
            let body = if starting {
                format!(
                    "Run {id} has not started its session after {} min; its terminal may show a dialog. Take over the terminal to look, or stop it.",
                    mins.max(1)
                )
            } else {
                format!(
                    "Run {id} has shown no activity (no hook signal, no terminal output) for {mins} min. Look at its terminal, send it a message, or stop it."
                )
            };
            self.ask(&id, r.run.task_id.clone(), AskKind::Stuck, body, None);
            tracing::warn!(run_id = id, was = %r.run.state, "run looks stuck");
            out.push(id);
        }
        out
    }

    /// Resume what a daemon crash interrupted (§7.5): every run whose adapter can resume gets a
    /// new run on the same session. Lossless only if it was idle with nothing in the background;
    /// any other state resumes with an `interrupted` ask. Archived tasks stay down.
    #[allow(clippy::too_many_lines)]
    pub async fn recover(
        &self,
        items: Vec<InterruptedRun>,
        killed_children: &HashSet<String>,
    ) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        // Those in the middle of something start before those that only wait at their prompt.
        let (mut cut_off, mut later) = (Vec::new(), Vec::new());
        for item in items {
            let (run, was) = (item.run.run.clone(), item.was);
            let ask = |body: String| {
                self.ask(
                    &run.id,
                    run.task_id.clone(),
                    AskKind::Interrupted,
                    body,
                    None,
                );
                // Not resumed: what waited on this leader goes to the person.
                if run.role == RunRole::Leader {
                    self.reroute_from_leader(&run.id);
                }
            };
            self.close_dead_dialogs(&run.id);
            // So is what it was stuck on (#678: it stayed open while the resumed run worked on).
            // Still blocked, the resumed run is asked again.
            let stuck = self
                .store
                .query(|c| c.ask_open_stuck_of_run(&run.id))
                .unwrap_or_default();
            for a in &stuck {
                self.dismiss(&a.id, "its run was interrupted by a Quoll restart");
            }
            if self.set_variant_aside(&item) {
                continue;
            }
            let task = run
                .task_id
                .as_ref()
                .and_then(|t| self.store.query(|c| c.task_row(t)).ok());
            // Nor does a finished task's agent start again: a session that was answering about it
            // resumes with the person's next message, or now if it was cut off.
            if task.as_ref().is_some_and(|t| {
                t.archived_at.is_some()
                    || matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
            }) {
                self.hand_back(&run.id, self.left_unread(&run, false).await);
                self.passed_on(&run.id);
                if let Some(t) = &task {
                    self.finish_answer(&item, t);
                }
                continue;
            }
            // A verifier's panel (who answered, what the worktree looked like) is the verify domain's: it
            // finishes or restarts the verification itself (#245); resumed here, the verifier's
            // verdict would reach no panel.
            if run.role == RunRole::Verifier {
                continue;
            }
            // Nor one whose tree was paused or cancelled just before the stop.
            let halted = run.task_id.as_ref().is_some_and(|t| {
                self.store
                    .query(|c| halted_after(c, t, &run.created_at))
                    .unwrap_or(false)
            });
            if halted {
                self.hand_back(&run.id, self.left_unread(&run, false).await);
                self.passed_on(&run.id);
                continue;
            }
            if self
                .start_never_started(&item, task.as_ref(), &mut report, &mut later)
                .await
            {
                continue;
            }
            let left = self.left_unread(&run, was == RunState::Idle).await;
            let resumable = self
                .adapters
                .get(&run.adapter)
                .is_some_and(|a| a.capabilities().resume);
            if run.session_ref.is_none() || !resumable {
                ask(format!(
                    "Run {} was {was} when the Quoll daemon stopped and cannot be resumed. Start it again.",
                    run.id
                ));
                report.asked.push(run.id.clone());
                self.hand_back(&run.id, left);
                self.passed_on(&run.id);
                continue;
            }
            // Idle is lossless only if nothing ran on in the background (Mac mini, 12/15).
            let background = self.had_background_work(&run.id) || killed_children.contains(&run.id);
            let lossless = self.was_idle(&run.id, was) && !background;
            // Told to go on now, it would only run into the usage limit again.
            let limited = self.is_limited();
            // The card a worker's stop left says it waits, also one from before that was kept.
            let on_card = task.as_ref().is_some_and(|t| {
                stuck
                    .iter()
                    .any(|a| carried_over(a, t.intent, &run.id, &run.id).is_some())
            });
            // An idle worker with a message waiting needs no other word to go on.
            let idle = lossless
                && (self.nothing_to_act_on(&run)
                    || Self::handed_over(&run, task.as_ref())
                    || on_card
                    || self.waits_for_word(&run)
                    || (run.role == RunRole::Worker && !left.is_empty()));
            let quiet = limited || idle;
            let brief = task
                .as_ref()
                .map(|t| task_brief(&t.title, &t.brief, &t.acceptance))
                .unwrap_or_default();
            let note = if quiet {
                ""
            } else if lossless {
                RESUME_NOTE_LOSSLESS
            } else if was == RunState::Idle {
                RESUME_NOTE_BACKGROUND
            } else {
                RESUME_NOTE_LOSSY
            };
            let again = Again::new(brief.clone(), note.to_owned());
            let req = StartRunRequest {
                task_id: run.task_id.clone(),
                role: run.role,
                purpose: run.purpose,
                brief,
                model: run.model.clone(),
                effort: run.effort.clone(),
                cwd: None,
                policy: None,
                adapter: None,
                resume: Some(crate::run_control::Resume {
                    from: run.id.clone(),
                    note: Some(note.to_owned()),
                }),
                interactive: false,
                headless: false,
                trial: None,
                follow_up: false,
                words: None,
            };
            let checked = self.rt.clock.now_iso();
            let started = match self.prepare(req, "system", None).await {
                Ok(p) => {
                    handover_told::carry(&self.sup.run_dir(&run.id), &self.sup.run_dir(&p.run.id));
                    self.queue(&p.run.id, left);
                    self.passed_on(&run.id);
                    let next = p.run.clone();
                    if was == RunState::Starting && run.resumed_from.is_none() {
                        lock(&self.st).nothing_said.insert(next.id.clone());
                    }
                    let resumed = Later {
                        prepared: p,
                        again,
                        was,
                    };
                    if quiet {
                        self.note_quiet_resume(&next.id, &checked);
                        later.push(resumed);
                    } else {
                        cut_off.push(resumed);
                    }
                    Ok(next)
                }
                Err(e) => {
                    self.hand_back(&run.id, left);
                    self.passed_on(&run.id);
                    Err(e)
                }
            };
            match started {
                Ok(next) => {
                    report.resumed.push(next.id.clone());
                    if limited {
                        self.limit_resumed(&run.id, &next.id, idle);
                    }
                    if run.role == RunRole::Leader {
                        self.reroute_leader(&run.id, &next.id);
                    }
                    // Its task still waits on the person for what the worker stopped at: one card,
                    // the newest, where older daemons left one more at every restart.
                    if let Some(t) = task.as_ref().filter(|_| next.state != RunState::Exited)
                        && let Some((reason, body)) = stuck
                            .iter()
                            .rev()
                            .find_map(|a| carried_over(a, t.intent, &run.id, &next.id))
                    {
                        self.card(&next, AskKind::Stuck, reason, body, Vec::new());
                    }
                    // The note from the restart before, about the run now resumed again (#677).
                    self.close_resume_notes(&run, "a later restart resumed it again");
                    // Its turn had already ended in an error: no step was cut. Resumed, it goes on,
                    // or fails again and says why on a card of its own.
                    let cut = was != RunState::Errored || background;
                    if !lossless && cut && !limited {
                        // The agent is told (`RESUME_NOTE_*`) and checks its step itself. A card had
                        // nothing for the person to do, one per agent at each restart (12/23): it is
                        // kept in the task's history only.
                        self.note_cut_step(&run, &next.id, was);
                        report.lossy.push(next.id.clone());
                    }
                    tracing::info!(from = run.id, to = next.id, %was, quiet, "run resumed after daemon restart");
                }
                Err(e) => {
                    let what = format!(
                        "Run {} was {was} when the Quoll daemon stopped; resuming it failed",
                        run.id
                    );
                    self.could_not_start(&run, was, killed_children.contains(&run.id), &what, &e);
                    if run.role == RunRole::Leader {
                        self.reroute_from_leader(&run.id);
                    }
                    report.asked.push(run.id.clone());
                    tracing::error!(run_id = run.id, error = %e, "resume failed");
                }
            }
        }
        cut_off.append(&mut later);
        self.start_when_ready(cut_off);
        report
    }

    /// The process that asked is gone, so nobody can act on an answer to its permission requests
    /// (Mac mini 12/16) or to what blocked it in its terminal (#678).
    pub(super) fn close_dead_dialogs(&self, run_id: &str) {
        self.close_stale_permissions(run_id, "its run was interrupted by a Quoll restart", None);
        self.close_blocked_asks(run_id);
    }

    /// What a later look at the task may need: a step was cut here.
    fn note_cut_step(&self, run: &Run, next: &str, was: RunState) {
        let Some(id) = run.task_id.clone() else {
            return;
        };
        let p = LogParams {
            id,
            kind: "note".into(),
            text: format!(
                "Run {} was {was} when the Quoll daemon stopped. Its session went on as {next}, told to check the step it was in.",
                run.id
            ),
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(run_id = run.id, error = %e, "could not note a resumed run");
        }
    }

    /// Cards of older daemons saying a step may not have finished when `run` was resumed: moot once it has
    /// carried on (a turn ended) or was resumed again (#677: one more piled up every restart).
    pub(super) fn close_resume_notes(&self, run: &Run, reason: &str) {
        let Some(task_id) = run.task_id.clone() else {
            return;
        };
        let mark = format!("was resumed as {}", run.id);
        let open = self
            .store
            .query(|c| {
                c.ask_all(&AskListParams {
                    task_id: Some(task_id),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })
            .unwrap_or_default();
        for a in open {
            if a.kind == AskKind::Interrupted && a.body.contains(&mark) {
                self.dismiss(&a.id, reason);
            }
        }
    }

    /// The session could not be resumed (gone, or it kept ending at once): start fresh from the brief, and say so.
    /// What was `waiting` for the run goes to the new one.
    pub(super) async fn resume_failed(&self, run: Run, brief: String, waiting: Vec<Queued>) {
        tracing::warn!(
            run_id = run.id,
            "resumed run exited at once; starting a fresh session"
        );
        self.close_resume_notes(&run, "its session did not open");
        let (brief, knows) = self.with_earlier_talk(&run, &brief);
        let req = StartRunRequest {
            task_id: run.task_id.clone(),
            role: run.role,
            purpose: run.purpose,
            brief,
            model: run.model.clone(),
            effort: run.effort.clone(),
            cwd: Some(run.cwd.clone()),
            policy: None,
            adapter: None,
            resume: None,
            interactive: false,
            headless: run.trial_id.is_some(),
            trial: run_trial(run.trial_id.as_ref(), run.variant),
            follow_up: self.is_follow_up(&run.id),
            words: None,
        };
        // The person just wrote to it or opened its task again, and the new session says that it
        // is new, as the task's history does: no card in Needs you.
        let written_to = lock(&self.st).written_to.remove(&run.id);
        let nothing_said = lock(&self.st).nothing_said.remove(&run.id);
        let started = Box::pin(self.start_run(req, "system")).await;
        match &started {
            Ok(fresh) => {
                for m in waiting {
                    if let Err(e) = self.send_to_run(&fresh.id, &m.text, m.origin).await {
                        tracing::warn!(run_id = fresh.id, error = %e, "the fresh run ended before a message reached it");
                        self.hand_back(&fresh.id, vec![m]);
                    }
                }
            }
            Err(_) => self.hand_back(&run.id, waiting),
        }
        match started {
            Ok(fresh) if written_to => {
                self.lead(&fresh);
                self.note_new_agent(&fresh);
            }
            // It reads the earlier conversation itself, or there was none: Quoll stopped as the
            // agent came up, and the card asked the person to say again what nobody had said
            // (exploratory test, 12/26).
            Ok(_) if knows || nothing_said => {}
            Ok(fresh) => self.tell_started_over(&run, &fresh),
            Err(e) => {
                let what = format!(
                    "Run {} could not resume its session, and a fresh start failed too",
                    run.id
                );
                self.could_not_start(&run, RunState::Working, false, &what, &e);
                tracing::error!(error = %e, "fresh start after failed resume failed");
            }
        }
    }

    /// Runs the DB still calls live all belong to an earlier daemon (§7.3): this one has spawned
    /// nothing yet. Whatever survives is killed (pid and start time checked) and the run is
    /// marked `interrupted`; what happens next is [`Runs::recover`]'s call.
    #[allow(clippy::similar_names)]
    pub async fn interrupt_previous_runs(&self) -> Vec<InterruptedRun> {
        let mut out = Vec::new();
        let active = self
            .store
            .query(captain_core::Core::runs_active)
            .unwrap_or_default();
        for rec in active {
            let id = rec.run.id.clone();
            if rec.run.state == RunState::Queued {
                // Never spawned (the daemon stopped between the row and the spawn).
                let after = self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "reconciler:never_started",
                    None,
                );
                // This daemon starts it instead, or resumes a leader that waited for its quiet resume.
                if let Some(run) =
                    after.filter(|r| starts_again(&r.run) || self.was_idle(&id, RunState::Queued))
                {
                    out.push(InterruptedRun {
                        run,
                        was: RunState::Queued,
                    });
                    continue;
                }
                tracing::warn!(run_id = id, "queued run dropped at daemon restart");
                continue;
            }
            if let (Some(pid), Some(start)) = (rec.pid, rec.pid_start.clone()) {
                let pid = i32::try_from(pid).unwrap_or(0);
                let pgid = rec.pgid.and_then(|g| i32::try_from(g).ok()).unwrap_or(pid);
                let proc = supervisor::proc_tree::ProcRef { pid, start };
                match self.ownership(&id, &proc).await {
                    supervisor::proc_tree::Ownership::Ours => {
                        supervisor::proc_tree::signal_group(
                            pgid,
                            nix::sys::signal::Signal::SIGTERM,
                        );
                        supervisor::proc_tree::kill_recorded(
                            &[proc],
                            self.opts.grace,
                            supervisor::proc_tree::list_processes,
                        )
                        .await;
                    }
                    supervisor::proc_tree::Ownership::Foreign => {
                        tracing::warn!(
                            run_id = id,
                            pid,
                            "recorded process is not this home's run (a copied database?); left alone"
                        );
                    }
                    supervisor::proc_tree::Ownership::Gone => {}
                }
            }
            if let Some(after) = self.transition(
                &id,
                RunState::Interrupted,
                Confidence::Certain,
                "reconciler:daemon_restart",
                None,
            ) {
                tracing::warn!(run_id = id, was = %rec.run.state, "run interrupted by daemon restart");
                out.push(InterruptedRun {
                    run: after,
                    was: rec.run.state,
                });
            }
        }
        out
    }

    /// Whether a recorded process is this home's run `run_id` (see `owned_by_run_dir`).
    async fn ownership(
        &self,
        run_id: &str,
        proc: &supervisor::proc_tree::ProcRef,
    ) -> supervisor::proc_tree::Ownership {
        let proc = proc.clone();
        let run_dir = self.opts.runs_dir.join(run_id);
        tokio::task::spawn_blocking(move || {
            // A listing can fail under load; try again before giving up and leaving the
            // process alone, which on this home's own restart would keep an orphan running.
            let mut listed = supervisor::proc_tree::list_processes();
            for _ in 0..2 {
                if matches!(&listed, Ok(rows) if !rows.is_empty()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
                listed = supervisor::proc_tree::list_processes();
            }
            supervisor::proc_tree::ownership_now(
                &proc,
                &run_dir,
                listed,
                supervisor::proc_tree::command_line,
            )
        })
        .await
        .unwrap_or(supervisor::proc_tree::Ownership::Foreign)
    }

    /// Startup cleanup without the DB (§7.3 step 3): a proc.json left in a run directory belongs
    /// to a previous daemon. Whatever of it is still alive is killed. Returns the runs whose
    /// recorded children (not only the root) were still running.
    pub async fn reap_orphans(&self) -> (usize, HashSet<String>) {
        let Ok(entries) = std::fs::read_dir(&self.opts.runs_dir) else {
            return (0, HashSet::new());
        };
        let records: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path().join("proc.json"))
            .filter_map(|path| Some((supervisor::proc_tree::read_proc_record(&path)?, path)))
            .collect();
        // All at once: each may take its whole grace, and nothing answers before the last is done.
        // Twelve agents with a stubborn background process each took 75 s (exploratory 12/23).
        let reaped = join_all(
            records
                .iter()
                .map(|(rec, path)| self.reap_orphan(rec, path)),
        )
        .await;
        let with_children = records.iter().zip(&reaped);
        let with_children = with_children
            .filter(|(_, had)| **had == Some(true))
            .map(|((rec, _), _)| rec.run_id.clone())
            .collect();
        (reaped.iter().flatten().count(), with_children)
    }

    /// Ends what is left of one recorded run. Whether work of its own was still alive, beside its
    /// root and our hooks; `None` when it is not this home's.
    async fn reap_orphan(
        &self,
        rec: &supervisor::proc_tree::ProcRecord,
        path: &Path,
    ) -> Option<bool> {
        // A live root that is not this run's means runs/ was copied from another home: its
        // whole tree belongs to that install. A dead root leaves only true orphans behind.
        let owner = self.ownership(&rec.run_id, &rec.root).await;
        if owner == supervisor::proc_tree::Ownership::Foreign {
            tracing::warn!(
                run_id = rec.run_id,
                pid = rec.root.pid,
                "proc.json names another home's live run (a copied runs directory?); left alone"
            );
            let _ = std::fs::remove_file(path);
            return None;
        }
        if owner == supervisor::proc_tree::Ownership::Ours {
            // The record's tree is up to 30 s old: the group catches what started since.
            supervisor::proc_tree::signal_group(rec.pgid, nix::sys::signal::Signal::SIGTERM);
        }
        let mut refs = vec![rec.root.clone()];
        refs.extend(rec.tree.iter().cloned());
        let (id, home) = (&rec.run_id, &self.opts.home);
        let killed = supervisor::left_behind::end(id, home, &refs, self.opts.grace).await;
        if !killed.pids.is_empty() {
            tracing::warn!(
                run_id = rec.run_id,
                ?killed,
                "killed orphaned run processes"
            );
        }
        let _ = std::fs::remove_file(path);
        // An agent whose terminal went with the daemon says so in a hook, and its status line runs
        // on its own: an idle one was told its background work was lost, and spent a turn on that.
        let work = |p: &&i32| **p != rec.root.pid && !killed.hooks.contains(p);
        Some(killed.pids.iter().any(|p| work(&p)))
    }

    /// Startup (§7.2 step 4): spooled hooks, then orphans, then runs the DB still calls live.
    /// Those are resumed unless the daemon is in safe mode, where each gets an ask instead and
    /// waits for the next normal start.
    /// Captain's run is the Captain domain's to resume.
    pub async fn reconcile(&self) -> Value {
        // An upgrade or a new PATH may be what fixes it.
        if !self.opts.safe_mode {
            self.close_early_exits();
        }
        let limited = self.load_limit();
        self.load_unanswered();
        let spooled = super::spool::take_spool(&self.opts.spool_dir);
        let replayed = spooled.len();
        for l in spooled {
            self.ingest_hook(&l.run_id, &l.event, l.payload, Some(l.at));
        }
        let (orphans, mut killed_children) = self.reap_orphans().await;
        let (captain, interrupted): (Vec<InterruptedRun>, Vec<InterruptedRun>) = self
            .interrupt_previous_runs()
            .await
            .into_iter()
            .partition(|i| i.run.run.role == RunRole::Captain);
        // Captain's run is resumed by the Captain domain right after this report: name it here so
        // a reader checking that Captain survived a restart is not misled by its absence (S 12/19).
        let captain: Vec<String> = captain.into_iter().map(|i| i.run.run.id).collect();
        let n = interrupted.len();
        let recovery = if self.opts.safe_mode {
            self.leave_for_later(interrupted, &killed_children)
        } else {
            let (mut items, left) = self.left_over(&mut killed_children);
            items.extend(interrupted);
            let report = self.recover(items, &killed_children).await;
            self.forget_left(left);
            report
        };
        if limited {
            self.wait_for_limit();
        }
        let out = serde_json::json!({
            "spooledSignals": replayed,
            "orphanedProcs": orphans,
            "interruptedRuns": n,
            "recovery": recovery,
            "captainInterrupted": captain,
        });
        tracing::info!(report = %out, "reconciled");
        out
    }
}
