//! Reads finished trees for lessons, one at a time, unless `"lessons": { "enabled": false }` is in
//! `config.json`. Off, what finishes is passed over, so that turning it on never pays for old work.
//!
//! A tree is read once it has been finished for a while and its pull requests are merged or closed:
//! until then a review may still teach something, or somebody archives it by mistake.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_adapters::{Adapter, Answer, NoAnswer, Question};
use captain_core::domains::lessons::{FinishedTree, Lesson, LessonListParams, ProposeParams};
use captain_core::domains::tasks::LogParams;
use captain_protocol::{CaptainError, ErrorCode};

use super::super::git::cmd::git;
use super::super::git::worktrees::Worktrees;
use super::super::proc::{self, Spec};
use super::super::subscriptions::task_prs::task_prs;
use super::super::text::clip;
use super::super::workspace_config;
use super::distil;
use crate::clock::iso_from_ms;
use crate::runtime::Runtime;
use crate::store::Store;

const SWEEP_S: f64 = 60.0;
const SETTLE_S: f64 = 300.0;
/// After a failure, and six times longer after each further one: it is mostly a usage limit, which
/// lasts for hours.
const PAUSE_S: f64 = 600.0;
const LONGEST_PAUSE_S: f64 = 6.0 * 3600.0;
const ANSWERS_WITHIN: Duration = Duration::from_secs(300);
/// The largest tree seen cost $0.11.
const MAX_COST_USD: f64 = 0.5;
const DOCS: [&str; 4] = ["README.md", "CONTRIBUTING.md", "CLAUDE.md", "AGENTS.md"];
const DOC_CHARS: usize = 9000;

pub struct Reading {
    pub(super) rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    pub(super) worktrees: Arc<Worktrees>,
    adapters: HashMap<String, Arc<dyn Adapter>>,
}

pub(super) fn failed(why: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, why)
}

impl Reading {
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, worktrees: Arc<Worktrees>) -> Self {
        Self {
            rt,
            store,
            worktrees,
            adapters: super::super::runs::default_adapters(),
        }
    }

    pub async fn run(self) {
        let sweep = self.rt.config.seconds("CAPTAIN_LESSONS_SWEEP_S", SWEEP_S);
        let mut pause = self.rt.config.seconds("CAPTAIN_LESSONS_PAUSE_S", PAUSE_S);
        let first_pause = pause;
        let mut wait = sweep;
        loop {
            tokio::select! {
                () = self.rt.shutdown.cancelled() => return,
                () = tokio::time::sleep(Duration::from_secs_f64(wait)) => {}
            }
            let swept = tokio::select! {
                () = self.rt.shutdown.cancelled() => return,
                swept = self.sweep() => swept,
            };
            if let Err(e) = swept {
                tracing::warn!(error = %e, seconds = pause, "could not read a task for lessons; pausing");
                wait = pause;
                pause = (pause * 6.0).min(LONGEST_PAUSE_S);
            } else {
                wait = sweep;
                pause = first_pause;
            }
        }
    }

    async fn sweep(&self) -> Result<(), CaptainError> {
        let cfg = workspace_config::load(&self.rt.config.home);
        // Neither on nor off: a typo passes nothing over.
        if cfg.usable("lessons").is_err() {
            return Ok(());
        }
        if !cfg.lessons.enabled {
            let now = self.rt.clock.now_iso();
            if !self.store.query(|c| c.lesson_unread(&now))?.is_empty() {
                self.store
                    .command_as("system", captain_core::Core::lesson_pass_over)?;
            }
            return Ok(());
        }
        let settle = self.rt.config.seconds("CAPTAIN_LESSONS_SETTLE_S", SETTLE_S);
        let ago = i64::try_from(Duration::from_secs_f64(settle).as_millis()).unwrap_or(i64::MAX);
        let settled = iso_from_ms(self.rt.clock.now_ms().saturating_sub(ago));
        // One at a time: the switch may be turned off while the model reads.
        for tree in self.store.query(|c| c.lesson_unread(&settled))? {
            if self.still_open(&tree)? {
                continue;
            }
            return self.read(&tree).await;
        }
        self.tidy().await
    }

    /// Done, but its work may still be sent back.
    fn still_open(&self, tree: &FinishedTree) -> Result<bool, CaptainError> {
        if tree.archived_at.is_some() {
            return Ok(false);
        }
        let prs = self.store.query(|c| task_prs(c, &tree.id, &|_| None))?;
        Ok(prs.items.iter().any(|pr| {
            let state = pr.status.as_ref().map(|s| s.state.as_str());
            !matches!(state, Some("MERGED" | "CLOSED"))
        }))
    }

    async fn read(&self, tree: &FinishedTree) -> Result<(), CaptainError> {
        let read_at = self.rt.clock.now_iso();
        let record = self.store.query(|c| c.lesson_record(&tree.id))?;
        let repo = self.worktrees.repo_of_tree(&tree.id).await?;
        let mut done = ProposeParams {
            task_id: tree.id.clone(),
            repo: repo.clone().unwrap_or_default(),
            read_at,
            lessons: Vec::new(),
        };
        // Lessons are for later tasks in the same repository.
        let (Some(repo), true) = (repo, record.telling) else {
            return self.propose(&done);
        };
        let noted = self.store.query(|c| {
            c.lesson_list(&LessonListParams {
                repo: Some(repo.clone()),
                ..LessonListParams::default()
            })
        })?;
        let noted: Vec<Lesson> = noted.items;
        let docs = self.docs(Path::new(&repo)).await;
        let prompt = distil::prompt(&tree.title, &record, &docs, &noted);
        let found = match self.ask(distil::SYSTEM, prompt).await {
            Ok(a) => distil::lessons(&a.text, &record, &noted).map(|l| (l, a.cost_usd)),
            // It would fail for any task: read this one once that is over, however long it takes.
            Err(no) if no.passes => return Err(failed(no.why)),
            Err(no) => Err(failed(no.why)),
        };
        match found {
            Ok((lessons, cost)) => {
                let what = match lessons.len() {
                    0 => "nothing here for later tasks".to_owned(),
                    n => format!(
                        "{n} noted for later tasks in this repository; drop what you do not want in the Library"
                    ),
                };
                let cost = cost.map_or_else(String::new, |c| format!(" (${c:.2})"));
                done.lessons = lessons;
                self.propose(&done)?;
                self.note(&tree.id, &format!("Lessons: {what}{cost}."))
            }
            Err(e) => {
                let over = self
                    .store
                    .command_as("system", |c, ctx| c.lesson_read_failed(ctx, &tree.id))?;
                if over {
                    let why = clip(&e.body.message, 300);
                    self.note(
                        &tree.id,
                        &format!("Lessons: could not read this task: {why}"),
                    )?;
                }
                Err(e)
            }
        }
    }

    fn propose(&self, p: &ProposeParams) -> Result<(), CaptainError> {
        let done = self
            .store
            .command_as("system", |c, ctx| c.lesson_propose(ctx, p));
        match done {
            // Deleted while the model read.
            Err(e) if e.code() == ErrorCode::NotFound => Ok(()),
            done => done.map(drop),
        }
    }

    fn note(&self, id: &str, text: &str) -> Result<(), CaptainError> {
        let p = LogParams {
            id: id.to_owned(),
            kind: "note".into(),
            text: text.to_owned(),
        };
        let done = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p));
        match done {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(()),
            done => done.map(drop),
        }
    }

    async fn docs(&self, repo: &Path) -> String {
        let opts = self.worktrees.git_options(repo);
        let mut out = Vec::new();
        for file in DOCS {
            let shown = git(repo, &["show", &format!("HEAD:{file}")], &opts).await;
            if shown.code == 0 {
                out.push(format!("## {file}\n{}", clip(&shown.stdout, DOC_CHARS)));
            }
        }
        out.join("\n\n")
    }

    pub(super) async fn ask(&self, system: &str, prompt: String) -> Result<Answer, NoAnswer> {
        let cfg = &self.rt.config;
        let q = Question {
            system: system.into(),
            prompt,
            model: cfg.var("CAPTAIN_LESSONS_MODEL").unwrap_or("sonnet").into(),
            max_cost_usd: MAX_COST_USD,
            host_env: cfg.vars().clone(),
            agent_path: cfg.var("CAPTAIN_CLAUDE_PATH").map(str::to_owned),
        };
        let (agent, plan) = self
            .adapters
            .values()
            .find_map(|a| Some((a, a.question_plan(&q)?)))
            .ok_or_else(|| NoAnswer {
                why: "no agent here answers a single question".into(),
                passes: true,
            })?;
        let out = proc::run(Spec {
            program: &plan.file,
            args: plan.args,
            cwd: Some(&cfg.home),
            env: plan.env,
            stdin: Some(&plan.stdin),
            timeout: ANSWERS_WITHIN,
            ..Spec::default()
        })
        .await;
        agent.answer(&out.stdout).map_err(|mut no| {
            let said = clip(&out.stderr, 300);
            if !said.is_empty() {
                no.why = format!("{}: {said}", no.why);
            }
            no.passes |= out.code == proc::NOT_STARTED;
            no
        })
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
