//! `task.report`: where a task's time and tokens went, its subtree included. Captain's own records
//! (runs, asks, worktree events) give the frame; each run's session log, read back through its
//! adapter, gives the model turns and tool calls inside it.

pub mod build;
pub mod context;
pub mod english;
pub mod hints;
pub mod improve;
#[cfg(test)]
mod kept_tests;
pub mod model;
pub mod result;
pub mod startup;
#[cfg(test)]
mod tests;
pub mod told;
mod unbilled;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use captain_adapters::{Adapter, ClosingReply, SessionCommand, SessionContext, SessionStep, pick};
use captain_core::domains::asks::AskListParams;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::TaskTreeParams;
use captain_core::{Ask, Run, Task};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use self::build::{
    DEFAULT_MAX_SEGMENTS, RunInput, TaskInput, build_run, build_tasks, segments_per_run,
};
use self::hints::{Lang, RunView, hints};
use self::improve::answer::ImproveParams;
use self::model::TaskReport;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::run_control::RunChanged;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportParams {
    pub id: String,
    pub max_segments_per_run: Option<usize>,
    pub lang: Option<String>,
}

/// Where an ended run's steps are kept, so the report outlives the agent's own log cleanup.
const STEPS_FILE: &str = "steps.json";
/// And the parts of its opening prompt (1.35.0).
const CONTEXT_FILE: &str = "context.json";
/// And its closing words (1.48.0).
const CLOSING_FILE: &str = "closing.json";
/// And its commands, whole: Claude deletes its logs after 30 days, and `steps.json` has only the
/// start of each, too little to find the steps that many tasks repeat.
const COMMANDS_FILE: &str = "commands.json";
const PAGE: i64 = 200;

pub struct Report {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    adapters: BTreeMap<String, Arc<dyn Adapter>>,
    subs: Mutex<Vec<Subscription>>,
    /// Held while a model reads what could be better.
    improving: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Report").finish_non_exhaustive()
    }
}

impl Report {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            adapters: pick::all(),
            subs: Mutex::new(Vec::new()),
            improving: tokio::sync::Mutex::new(()),
        })
    }

    /// Keep an ended run's steps now: the agent's own log may be cleaned up before anyone asks.
    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        if run.ended_at.is_none() || run.session_ref.is_none() {
            return;
        }
        let me = Arc::clone(self);
        let run = run.clone();
        tokio::task::spawn_blocking(move || {
            let _ = me.steps_of(&run);
            let _ = me.context_of(&run);
            let _ = me.closing_of(&run);
            let _ = me.commands_of(&run);
        });
    }

    pub fn report(&self, p: &ReportParams) -> Result<TaskReport, CaptainError> {
        let now = self.rt.clock.now_ms();
        let tasks = self.subtree(&p.id)?;
        let root_id = tasks.first().map(|t| t.task.id.clone()).unwrap_or_default();
        let mut inputs = Vec::new();
        let mut checks = Vec::new();
        for t in &tasks {
            let asks = self.asks_of(&t.task.id)?;
            // A plan check reads the split before any work: it is planning, not execution, and a
            // task that has not started has no report yet (Luke 12/20).
            let (plan, work): (Vec<_>, Vec<_>) = self
                .runs_of(&t.task.id)?
                .into_iter()
                .partition(|r| r.purpose == Some(captain_core::RunPurpose::PlanCheck));
            // Still counted apart, in `planning` and the role table (1.34.0).
            for run in plan {
                let steps = self.steps_of(&run);
                checks.push(RunInput {
                    run,
                    steps,
                    asks: Vec::new(),
                });
            }
            for run in work {
                let steps = self.steps_of(&run);
                let mine = asks
                    .iter()
                    .filter(|a| a.run_id.as_deref() == Some(run.id.as_str()))
                    .cloned()
                    .collect();
                inputs.push(RunInput {
                    run,
                    steps,
                    asks: mine,
                });
            }
        }
        inputs.sort_by(|a, b| a.run.created_at.cmp(&b.run.created_at));
        let max = segments_per_run(
            p.max_segments_per_run.unwrap_or(DEFAULT_MAX_SEGMENTS),
            inputs.len(),
        );
        let lang = Lang::parse(p.lang.as_deref());
        let built: Vec<_> = inputs
            .iter()
            .map(|i| {
                let (mut r, segs) = build_run(i, now, max);
                if lang == Lang::En {
                    english::run(&mut r);
                }
                r.context = self.context_of(&i.run).map(|c| {
                    let read = model::read_ratio(&r.model);
                    context::context_of(&c, &segs, &r.totals, i.run.cost_usd, read)
                });
                (r, segs)
            })
            .collect();
        let runs: Vec<_> = built.iter().map(|(r, _)| r.clone()).collect();
        let report_tasks = build_tasks(&tasks, &runs, now);
        let by_id: HashMap<&str, &Task> = tasks
            .iter()
            .map(|t| (t.task.id.as_str(), &t.task))
            .collect();
        let views: Vec<RunView<'_>> = built
            .iter()
            .zip(&inputs)
            .map(|((r, segs), i)| RunView {
                run: r,
                segs,
                task: r.task_id.as_deref().and_then(|id| by_id.get(id).copied()),
                trial: i.run.trial_id.is_some(),
                lang,
            })
            .collect();
        let hints = hints(&views, report_tasks.first(), lang);
        let checks: Vec<_> = checks.iter().map(|i| build_run(i, now, 0).0).collect();
        Ok(TaskReport {
            root_id,
            generated_at: crate::clock::iso_from_ms(now),
            tasks: report_tasks,
            by_role: startup::by_role(&runs, &checks),
            planning: startup::planning(&checks),
            runs,
            hints,
        })
    }

    /// The task and its descendants, depth first, parents before children.
    fn subtree(&self, id: &str) -> Result<Vec<TaskInput>, CaptainError> {
        let root = self.store.query(|c| c.task_get(id))?;
        let root_id = root.task.task.id.clone();
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(root_id.clone()),
                depth: None,
                include_archived: Some(true),
            })
        })?;
        let mut kids: HashMap<Option<String>, Vec<Task>> = HashMap::new();
        for n in tree.nodes {
            kids.entry(n.task.parent_id.clone())
                .or_default()
                .push(n.task);
        }
        for v in kids.values_mut() {
            v.sort_by(|a, b| a.ord.total_cmp(&b.ord));
        }
        let mut out = Vec::new();
        let mut stack = vec![(root.task.task, 0u64)];
        while let Some((t, depth)) = stack.pop() {
            if let Some(children) = kids.remove(&Some(t.id.clone())) {
                for c in children.into_iter().rev() {
                    stack.push((c, depth + 1));
                }
            }
            out.push(TaskInput { task: t, depth });
        }
        Ok(out)
    }

    fn runs_of(&self, task_id: &str) -> Result<Vec<Run>, CaptainError> {
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.store.query(|c| {
                c.run_list(&RunListParams {
                    task_id: Some(task_id.to_owned()),
                    cursor: cursor.clone(),
                    limit: Some(PAGE),
                    ..RunListParams::default()
                })
            })?;
            out.extend(page.items);
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => return Ok(out),
            }
        }
    }

    fn asks_of(&self, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.store.query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(task_id.to_owned()),
                    cursor: cursor.clone(),
                    limit: Some(PAGE),
                    ..AskListParams::default()
                })
            })?;
            out.extend(page.items);
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => return Ok(out),
            }
        }
    }

    /// The run's session steps: kept ones for an ended run, else read from the agent's log (and
    /// kept once the run has ended).
    fn steps_of(&self, run: &Run) -> Option<Vec<SessionStep>> {
        self.kept_or_read(run, STEPS_FILE, |a, log| Some(a.session_steps(log)))
    }

    /// The parts of the run's opening prompt, kept like its steps.
    fn context_of(&self, run: &Run) -> Option<SessionContext> {
        self.kept_or_read(run, CONTEXT_FILE, |a, log| a.session_context(log))
    }

    /// What the run's agent said last, kept like its steps.
    fn closing_of(&self, run: &Run) -> Option<ClosingReply> {
        self.kept_or_read(run, CLOSING_FILE, |a, log| a.session_closing(log))
    }

    /// The run's shell commands, kept like its steps.
    fn commands_of(&self, run: &Run) -> Option<Vec<SessionCommand>> {
        self.kept_or_read(run, COMMANDS_FILE, |a, log| Some(a.session_commands(log)))
    }

    fn kept_or_read<T: serde::Serialize + serde::de::DeserializeOwned>(
        &self,
        run: &Run,
        file: &str,
        parse: impl Fn(&dyn Adapter, &str) -> Option<T>,
    ) -> Option<T> {
        let dir = self.rt.config.runs_dir.join(&run.id);
        let kept = dir.join(file);
        if run.ended_at.is_some()
            && let Ok(text) = std::fs::read_to_string(&kept)
            && let Ok(v) = serde_json::from_str::<T>(&text)
        {
            return Some(v);
        }
        let v = self.read_session(run, parse)?;
        if run.ended_at.is_some() {
            keep(&dir, &kept, &v);
        }
        Some(v)
    }

    fn read_session<T>(
        &self,
        run: &Run,
        parse: impl Fn(&dyn Adapter, &str) -> Option<T>,
    ) -> Option<T> {
        let adapter = self.adapters.get(&run.adapter)?;
        let session = run.session_ref.as_deref()?;
        let text = log_of(&self.rt, adapter.as_ref(), run, session)?;
        parse(adapter.as_ref(), &text)
    }
}

/// The log in `dir` whose name ends in the session's id.
pub(crate) fn log_in(dir: &Path, session: &str) -> Option<PathBuf> {
    let end = format!("{session}.jsonl");
    let mut files = std::fs::read_dir(dir).ok()?.flatten();
    files
        .find(|f| f.file_name().to_string_lossy().ends_with(&end))
        .map(|f| f.path())
}

fn log_of(rt: &Runtime, adapter: &dyn Adapter, run: &Run, session: &str) -> Option<String> {
    // The agent sees the resolved directory (macOS: /var → /private/var).
    let mut paths = Vec::new();
    if let Ok(real) = std::fs::canonicalize(&run.cwd) {
        let real = real.display().to_string();
        paths.extend(adapter.session_log_paths(rt.config.vars(), &real, session));
    }
    paths.extend(adapter.session_log_paths(rt.config.vars(), &run.cwd, session));
    let dirs = adapter.session_log_dirs(rt.config.vars(), session);
    paths.extend(dirs.iter().filter_map(|d| log_in(d, session)));
    read_log(&paths)
}

/// The shell commands of a run so far, also one still under way. `None`: its log cannot be read.
pub(crate) fn commands_so_far(rt: &Runtime, run: &Run) -> Option<Vec<SessionCommand>> {
    let adapter = pick::all().remove(&run.adapter)?;
    let log = log_of(rt, adapter.as_ref(), run, run.session_ref.as_deref()?)?;
    Some(adapter.session_commands(&log))
}

/// The first of these logs that is there. A damaged byte costs its own line, not the whole log.
fn read_log(paths: &[PathBuf]) -> Option<String> {
    let bytes = paths.iter().find_map(|p| std::fs::read(p).ok())?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn keep<T: serde::Serialize>(dir: &Path, file: &PathBuf, v: &T) {
    if !dir.is_dir() {
        return;
    }
    let Ok(text) = serde_json::to_string(v) else {
        return;
    };
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Session logs can be long to read: not on the threads that answer everything else.
async fn off_thread<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, CaptainError> + Send + 'static,
) -> Result<T, CaptainError> {
    tokio::task::spawn_blocking(read)
        .await
        .unwrap_or_else(|e| Err(CaptainError::new(ErrorCode::Internal, e.to_string())))
}

impl Domain for Report {
    fn name(&self) -> &'static str {
        "report"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("task.report", move |p: ReportParams, _: Call| {
            let me = Arc::clone(&me);
            off_thread(move || me.report(&p))
        })?;
        let me = Arc::clone(&self);
        reg.method("task.result", move |p: result::ResultParams, _: Call| {
            let me = Arc::clone(&me);
            off_thread(move || me.result(&p))
        })?;
        let me = Arc::clone(&self);
        reg.method("task.improve", move |p: ImproveParams, _: Call| {
            Arc::clone(&me).improve(p)
        })?;
        let me = Arc::clone(&self);
        reg.method("run.steps", move |p: told::StepsParams, _: Call| {
            let me = Arc::clone(&me);
            off_thread(move || me.steps(&p))
        })?;
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self
            .rt
            .bus
            .on(move |RunChanged(run): &RunChanged| me.on_run_changed(run));
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Box::pin(async {})
    }
}
