//! What the verify commands say while they run (`verdict.checks`, 1.66.0). A verdict keeps only the
//! output of the one that failed, and only at the end. Those before a verifier are kept beside its
//! run, and those that failed beside the worker's, whose next failure replaces them: they go when
//! that run is cleaned up.

use std::collections::HashMap;
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::super::in_flight::InFlightFile;
use super::super::plain::plain;
use super::super::shell::{CommandResult, Jail, OUTPUT_TAIL, heard_command};
use super::Verify;
use crate::clock::Clock;
use crate::domain::{Call, Registry};
use crate::domains::proc::{Said, said};
use crate::files::write_private_json;
use crate::own_lock::lock;
use crate::supervisor::proc_tree::{ProcRef, ProcRow, collect_tree, kill_recorded, list_processes};

const FILE: &str = "checks.json";
/// How long a command left running may take to end once asked.
const END_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChecksParams {
    task_id: String,
    run_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Waiting,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    command: String,
    state: State,
    started_at: Option<String>,
    ended_at: Option<String>,
    output: String,
}

impl Check {
    const fn waiting(command: String) -> Self {
        Self {
            command,
            state: State::Waiting,
            started_at: None,
            ended_at: None,
            output: String::new(),
        }
    }
}

#[derive(Debug, Default)]
struct Shown {
    checks: Mutex<Vec<Check>>,
    /// The output of the command that runs now.
    now: Mutex<Arc<Said>>,
}

async fn processes() -> Vec<ProcRow> {
    let rows = tokio::task::spawn_blocking(list_processes).await;
    rows.ok().and_then(Result::ok).unwrap_or_default()
}

impl Shown {
    fn read(&self) -> Vec<Check> {
        let mut checks = lock(&self.checks).clone();
        if let Some(c) = checks.iter_mut().find(|c| c.state == State::Running) {
            plain(&said(&lock(&self.now), OUTPUT_TAIL))
                .trim()
                .clone_into(&mut c.output);
        }
        checks
    }
}

/// The verify commands under way, by task.
#[derive(Debug)]
pub struct Checks {
    shown: Mutex<HashMap<String, Arc<Shown>>>,
    /// The process of each. A daemon that is killed does not take it along: the next one ran the
    /// commands beside it, and the second failed on the port or lock file the first still had, so
    /// good work went back to its worker (exploratory C30, 12/24).
    running: InFlightFile<ProcRef>,
}

impl Checks {
    pub fn new(home: &Path) -> Self {
        let running = InFlightFile::named(home, "checks-running.json");
        running.load();
        Self {
            shown: Mutex::default(),
            running,
        }
    }

    /// Ends the command an earlier check of the task left running, if it is still that process.
    pub(super) async fn end_left(&self, task_id: &str) {
        let Some(left) = self.running.get(task_id) else {
            return;
        };
        let rows = processes().await;
        let mut tree = Vec::new();
        if rows.iter().any(|r| left.is_still(&r.as_ref())) {
            tree.extend(
                collect_tree(&rows, left.pid, left.pid)
                    .iter()
                    .map(ProcRow::as_ref),
            );
        }
        if !tree.is_empty() {
            tracing::info!(
                task_id,
                pid = left.pid,
                "ending a verify command left running"
            );
            kill_recorded(&tree, END_WAIT, list_processes).await;
        }
        self.over(task_id, &left);
    }

    /// Notes the process `pid` of a command, and returns once it has one.
    async fn note(&self, task_id: &str, mut pid: watch::Receiver<i32>) -> Option<ProcRef> {
        pid.changed().await.ok()?;
        let pid = *pid.borrow();
        let row = processes().await.into_iter().find(|r| r.pid == pid)?;
        self.running.set(task_id, row.as_ref());
        Some(row.as_ref())
    }

    /// A newer check of the task may have noted its own command since.
    fn over(&self, task_id: &str, ended: &ProcRef) {
        self.running.update(|m| {
            if m.get(task_id) == Some(ended) {
                m.remove(task_id);
            }
        });
    }

    pub fn begin<'a>(&'a self, task_id: &str, commands: &[String], clock: &'a Clock) -> Live<'a> {
        let waiting = commands.iter().cloned().map(Check::waiting);
        let shown = Arc::new(Shown {
            checks: Mutex::new(waiting.collect()),
            now: Mutex::default(),
        });
        if !commands.is_empty() {
            lock(&self.shown).insert(task_id.to_owned(), Arc::clone(&shown));
        }
        Live {
            all: self,
            clock,
            task_id: task_id.to_owned(),
            shown,
        }
    }

    fn read(&self, task_id: &str) -> Vec<Check> {
        let shown = lock(&self.shown).get(task_id).cloned();
        shown.map(|s| s.read()).unwrap_or_default()
    }
}

/// One round of verify commands; no longer shown as under way once dropped.
#[derive(Debug)]
pub struct Live<'a> {
    all: &'a Checks,
    clock: &'a Clock,
    task_id: String,
    shown: Arc<Shown>,
}

impl Live<'_> {
    pub fn is_empty(&self) -> bool {
        lock(&self.shown.checks).is_empty()
    }

    /// Runs them in order, up to the first that fails. Again from the start when called again.
    pub async fn run(&self, cwd: &Path, timeout: Duration, jail: &Jail) -> Vec<CommandResult> {
        let count = {
            let mut checks = lock(&self.shown.checks);
            for c in checks.iter_mut() {
                *c = Check::waiting(std::mem::take(&mut c.command));
            }
            checks.len()
        };
        let mut results = Vec::with_capacity(count);
        for n in 0..count {
            let r = self.run_one(n, cwd, timeout, jail).await;
            let ok = r.ok;
            results.push(r);
            if !ok {
                break;
            }
        }
        results
    }

    async fn run_one(&self, n: usize, cwd: &Path, timeout: Duration, jail: &Jail) -> CommandResult {
        let heard = Arc::new(Said::default());
        *lock(&self.shown.now) = Arc::clone(&heard);
        let command = self
            .change(n, |c| {
                c.state = State::Running;
                c.started_at = Some(self.clock.now_iso());
                c.command.clone()
            })
            .unwrap_or_default();
        let (tell, pid) = watch::channel(0);
        let mut runs = pin!(heard_command(
            &command,
            cwd,
            timeout,
            jail,
            Some(&heard),
            Some(&tell)
        ));
        let r = tokio::select! {
            r = &mut runs => r,
            noted = self.all.note(&self.task_id, pid) => {
                let r = runs.await;
                if let Some(p) = noted {
                    self.all.over(&self.task_id, &p);
                }
                r
            }
        };
        self.change(n, |c| {
            c.state = if r.ok { State::Passed } else { State::Failed };
            c.ended_at = Some(self.clock.now_iso());
            c.output.clone_from(&r.output);
        });
        r
    }

    fn change<R>(&self, n: usize, f: impl FnOnce(&mut Check) -> R) -> Option<R> {
        lock(&self.shown.checks).get_mut(n).map(f)
    }

    /// Kept beside the verifiers that started after them, or the worker they send back to work.
    pub fn keep(&self, runs_dir: &Path, runs: &[String]) {
        let checks = self.shown.read();
        if checks.is_empty() {
            return;
        }
        for run in runs {
            let dir = runs_dir.join(run);
            let written = std::fs::create_dir_all(&dir)
                .and_then(|()| write_private_json(&dir.join(FILE), &checks));
            // The check goes on; only looking back at these commands is lost.
            if let Err(e) = written {
                tracing::warn!(run, error = %e, "could not keep the verify commands' output");
            }
        }
    }
}

impl Drop for Live<'_> {
    fn drop(&mut self) {
        let mut all = lock(&self.all.shown);
        // A check withdrawn meanwhile may have made room for a newer one.
        if all
            .get(&self.task_id)
            .is_some_and(|s| Arc::ptr_eq(s, &self.shown))
        {
            all.remove(&self.task_id);
        }
    }
}

fn kept(runs_dir: &Path, run_id: &str) -> Vec<Check> {
    // No file: no commands ran before it, or an older daemon ran them.
    std::fs::read(runs_dir.join(run_id).join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

impl Verify {
    fn read_checks(&self, p: &ChecksParams) -> Result<Vec<Check>, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task.id;
        let Some(run) = &p.run_id else {
            return Ok(self.checks.read(&task));
        };
        let run = self.store.query(|c| c.run_get(run))?.run;
        if run.task_id.as_deref() != Some(task.as_str()) {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!("run {} did not check task {task}", run.id),
            ));
        }
        Ok(kept(&self.rt.config.runs_dir, &run.id))
    }

    pub(super) fn register_checks(
        self: &Arc<Self>,
        reg: &mut Registry,
    ) -> Result<(), CaptainError> {
        let me = Arc::clone(self);
        reg.sync("verdict.checks", move |p: ChecksParams, _: &Call| {
            let commands = me.read_checks(&p)?;
            Ok(serde_json::json!({ "commands": commands }))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command};

    use super::*;

    fn slow() -> Child {
        let mut c = Command::new("sh");
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        // A bare `wait` succeeds when `sleep` is ended a moment before the shell (CI, 12/26).
        c.args(["-c", "sleep 60 & wait $!"]).spawn().unwrap()
    }

    async fn noted(home: &Path, child: &Child) -> ProcRef {
        let (tell, pid) = watch::channel(0);
        tell.send_replace(i32::try_from(child.id()).unwrap());
        Checks::new(home).note("t_1", pid).await.unwrap()
    }

    #[tokio::test]
    async fn a_command_of_a_killed_daemon_is_ended_before_the_next_check() {
        let home = tempfile::tempdir().unwrap();
        let mut old = slow();
        noted(home.path(), &old).await;

        let next = Checks::new(home.path());
        next.end_left("t_2").await;
        assert!(old.try_wait().unwrap().is_none(), "of another task");
        next.end_left("t_1").await;
        assert!(!old.wait().unwrap().success());
        assert!(Checks::new(home.path()).running.all().is_empty());
    }

    #[tokio::test]
    async fn another_process_with_its_number_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let mut other = slow();
        let mut of = noted(home.path(), &other).await;
        of.start.push('0');
        let next = Checks::new(home.path());
        next.running.set("t_1", of);
        next.end_left("t_1").await;
        assert!(other.try_wait().unwrap().is_none());
        let group = nix::unistd::Pid::from_raw(i32::try_from(other.id()).unwrap());
        nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL).unwrap();
        other.wait().unwrap();
    }
}
