//! What Captain is told about: ended runs, trials, asks and tasks that changed.

use captain_core::{Origin, RunPurpose, RunRole};
use serde_json::Value;

use super::Captain;
use crate::domains::captain::news::{needs_no_answer, quiet_tree, routine_end, task_news};
use crate::domains::runs::ended_for_restart;
use crate::domains::scheduler::after_merge;
use crate::events::PublishedEvent;
use crate::run_control::short_id;

/// Who created a task, as Captain reads it: the person, Captain itself, or a run.
pub(super) fn creator_label(actor: &str) -> String {
    match actor {
        "user" => "the person, by hand".to_owned(),
        "captain" => "you".to_owned(),
        _ => actor_label(actor),
    }
}

/// `run:r_<32 hex>` → `run r_1a2b3c4d`: the short form people and Captain use.
pub(super) fn actor_label(actor: &str) -> String {
    actor
        .strip_prefix("run:")
        .map_or_else(|| actor.to_owned(), |id| format!("run {}", short_id(id)))
}

impl Captain {
    /// Captain exits, agents' runs end, tasks change state, asks routed to Captain (§11).
    pub(super) async fn on_core_event(&self, e: &PublishedEvent) {
        let j = &e.json;
        let kind = j.get("type").and_then(Value::as_str).unwrap_or_default();
        let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
        if kind == "ask.answered"
            && let Some(me) = self.me.upgrade()
        {
            let (id, by) = (e.entity_id.clone(), actor.to_owned());
            // Takes the serial lock: never inside this listener, which delivers Captain's input.
            tokio::spawn(async move { me.on_ask_answered(&id, &by).await });
        }
        let current = self.lock().run_id.clone();
        if kind == "run.ended" && current.as_deref() == Some(e.entity_id.as_str()) {
            {
                let st = self.lock();
                if st.switched_out.contains(&e.entity_id) || st.shutting_down {
                    return;
                }
            }
            if let Ok(run) = self.runs.get(&e.entity_id) {
                self.ended(&run);
            }
            return;
        }
        if kind == "source.observed" {
            self.pr_seen(j);
            if self.live().is_some()
                && let Some(text) = self.wrote_themselves(j)
            {
                self.notify(Origin::Agent, &text).await;
            }
            return;
        }
        if self.live().is_none() {
            return;
        }
        let own = current.as_ref().map(|id| format!("run:{id}"));
        if actor == "captain" || Some(actor) == own.as_deref() {
            match kind {
                "task.created" => self.made(&e.entity_id, j),
                "task.updated" => self.reworded(&e.entity_id, j),
                "plan.prose_set" => self.changed_for(&e.entity_id),
                _ => {}
            }
            return;
        }
        let text = match kind {
            "run.ended" => self.run_ended_news(&e.entity_id),
            "task.updated" => {
                let intent = j
                    .get("payload")
                    .and_then(|p| p.get("after"))
                    .and_then(|a| a.get("intent"))
                    .and_then(Value::as_str);
                match intent {
                    Some("done") => self
                        .task_news(&e.entity_id, "done", actor)
                        .or_else(|| self.part_again_news(&e.entity_id)),
                    Some(i @ ("verify" | "blocked")) => self.task_news(&e.entity_id, i, actor),
                    _ => self.structure_news(kind, &e.entity_id, j, actor),
                }
            }
            "task.created" | "task.deleted" | "task.archived" | "task.unarchived"
            | "task.moved" => self.structure_news(kind, &e.entity_id, j, actor),
            "ask.created" => self.ask_news(&e.entity_id),
            "ask.dismissed" if actor == "system" => self.last_question(&e.entity_id),
            "task.logged" if actor == "system" => after_merge::news(j)
                .map(str::to_owned)
                .or_else(|| self.broken_news(&e.entity_id, j)),
            "artifact.added" => self.part_pr_news(j),
            "trial.done" => self.trial_news(&e.entity_id, j),
            _ => None,
        };
        let done = kind == "task.updated"
            && j.pointer("/payload/after/intent").and_then(Value::as_str) == Some("done");
        if let Some(t) = text
            && !(done && self.hold_done(&e.entity_id, &t))
        {
            let t = if done && !needs_no_answer(&t) {
                t + &self.left_open(&e.entity_id)
            } else {
                t
            };
            if needs_no_answer(&t) {
                self.mention(Origin::Agent, &t);
            } else {
                self.notify(Origin::Agent, &t).await;
            }
        }
    }

    fn run_ended_news(&self, run_id: &str) -> Option<String> {
        let run = self.runs.get(run_id).ok()?;
        // Stopped at the trust dialog and started again by the daemon: nothing for Captain to do.
        // A trial's variants and verifiers end in bulk; only the trial's end is news (§21.2).
        if run.role == RunRole::Captain || ended_for_restart(&run) || run.trial_id.is_some() {
            return None;
        }
        // The person stopped it themselves: telling Captain only fills its terminal with
        // Claude's long relay notice (desktop acceptance 12/20).
        if self.runs.stopped_by_person(&run.id) {
            return None;
        }
        let task = run
            .task_id
            .as_deref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map(|g| g.task);
        if let Some(t) = &task
            && routine_end(&run, Some(t.task.intent))
            && (self.opts.auto_verify || self.quiet_tree(&t.task.id))
        {
            return None;
        }
        let exit = run
            .exit_code
            .map_or_else(String::new, |c| format!(" (exit {c})"));
        // A plan check runs as a verifier; named by its role, Captain told the person "the
        // verifier finished" about a draft nobody had verified (#194).
        let job = if run.purpose == Some(RunPurpose::PlanCheck) {
            "plan check".to_owned()
        } else {
            run.role.to_string()
        };
        let on = task.as_ref().map_or_else(String::new, |t| {
            format!(" on task {}", self.task_ref(&t.task.id, &t.task.title))
        });
        Some(format!(
            "Run {} ({job}{on}) ended: {}{exit}.",
            short_id(&run.id),
            run.state
        ))
    }

    fn trial_news(&self, task_id: &str, j: &Value) -> Option<String> {
        let trial = j.get("payload")?.get("trialId")?.as_str()?;
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task;
        if self.quiet_tree(&task.task.id) {
            return None;
        }
        Some(format!(
            "Eval {trial} on task {} is done: compare with `capi eval show {trial}`.",
            self.task_ref(&task.task.id, &task.task.title)
        ))
    }

    pub(super) fn task_news(&self, task_id: &str, intent: &str, actor: &str) -> Option<String> {
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task;
        // The daemon starts the check itself, and its outcome is news of its own. Told of it, and of
        // the verifier's and the worker's end, Captain answered "ok" three times for one small task
        // and read the whole conversation again each time (a day with real Claude, 12/24).
        if intent == "verify" && self.opts.auto_verify {
            return None;
        }
        // In a driven tree only the outcome of the whole is news: done or blocked at the top.
        if (task.task.parent_id.is_some() || intent == "verify") && self.quiet_tree(&task.task.id) {
            return None;
        }
        let what = self.task_ref(&task.task.id, &task.task.title);
        Some(task_news(&what, intent, actor, &actor_label(actor)))
    }

    fn ask_news(&self, ask_id: &str) -> Option<String> {
        let ask = self.store.query(|c| c.ask_get(ask_id)).ok()?.ask;
        if ask.route_to != "captain" {
            return None;
        }
        let on = ask
            .task_id
            .as_deref()
            .map_or_else(String::new, |t| format!(" on task {}", short_id(t)));
        Some(format!(
            "Question {} from {}{on}: {}\nAnswer it with `capi ask answer {} --text \"…\"`, or ask the person.",
            short_id(&ask.id),
            ask.author,
            ask.body,
            short_id(&ask.id)
        ))
    }

    /// A task as Captain reads it in an event: with who created it (#194).
    pub(super) fn task_ref(&self, id: &str, title: &str) -> String {
        let by = self
            .store
            .query(|c| c.creator_of("task", id))
            .ok()
            .flatten();
        let by = by.map_or_else(String::new, |a| {
            format!(" (created by {})", creator_label(&a))
        });
        format!("{} \"{title}\"{by}", short_id(id))
    }

    pub(super) fn quiet_tree(&self, task_id: &str) -> bool {
        self.store
            .query(|c| {
                let nodes = c.task_nodes()?;
                Ok(quiet_tree(&nodes, task_id, self.opts.scheduler_on, |id| {
                    c.approved_from_draft(id).unwrap_or(false)
                }))
            })
            .unwrap_or(false)
    }
}
