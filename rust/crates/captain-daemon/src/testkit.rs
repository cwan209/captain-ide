//! Fixtures for unit tests of the domains: a runtime, a store over an in-memory core, git repos.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::large_enum_variant
)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{Core, Task, TaskCreateParams, TaskIntent};

use crate::caller::UserKey;
use crate::clock::Clock;
use crate::config::DaemonConfig;
use crate::runtime::Runtime;
use crate::store::Store;

pub fn runtime_at(home: &Path) -> Arc<Runtime> {
    runtime_with(home, &[])
}

/// A test-mode runtime with extra environment variables.
pub fn runtime_with(home: &Path, vars: &[(&str, &str)]) -> Arc<Runtime> {
    let mut all = vec![
        (
            "CAPTAIN_HOME".to_owned(),
            home.to_string_lossy().into_owned(),
        ),
        ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
    ];
    all.extend(vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let cfg = DaemonConfig::from_vars(all, Path::new("/")).unwrap();
    Runtime::with_key(
        cfg,
        Clock::fixed(1_797_000_000_000),
        UserKey::from_secret("k"),
    )
}

pub fn runtime() -> Arc<Runtime> {
    runtime_at(Path::new("/tmp/captain-unit-test"))
}

pub fn store(rt: &Arc<Runtime>) -> Arc<Store> {
    Store::new(Core::open_in_memory().unwrap(), Arc::clone(rt))
}

pub fn create(store: &Store, v: serde_json::Value) -> Task {
    let p: TaskCreateParams = serde_json::from_value(v).unwrap();
    store
        .command_as("user", |c, ctx| c.task_create(ctx, &p))
        .unwrap()
        .task
}

pub fn set_intent(store: &Store, id: &str, intent: TaskIntent) -> Task {
    let t = store.query(|c| c.task_get(id)).unwrap().task.task;
    let p = UpdateParams {
        id: id.to_owned(),
        expect_version: t.version,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    store
        .command_as("user", |c, ctx| c.task_update(ctx, &p))
        .unwrap()
        .task
}

/// `git` in `dir` with a fixed identity, panicking on failure.
pub fn sh_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on `main` with one commit holding `README.md`.
pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    sh_git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    sh_git(dir, &["add", "."]);
    sh_git(dir, &["commit", "-q", "-m", "init"]);
}

/// Commit `content` to `file` in `dir`.
pub fn commit_file(dir: &Path, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    sh_git(dir, &["add", "."]);
    sh_git(dir, &["commit", "-q", "-m", &format!("edit {file}")]);
}

/// A run row of `role` on `task_id`, started (live).
pub fn live_run(
    store: &Store,
    task_id: Option<&str>,
    role: captain_core::RunRole,
) -> captain_core::Run {
    use captain_core::domains::runs::{CreateRunParams, StartedParams};
    let p: CreateRunParams = serde_json::from_value(serde_json::json!({
        "taskId": task_id, "role": role, "adapter": "fake", "model": "haiku",
        "cwd": "/tmp", "runToken": format!("tok-{:032}", rand_suffix()), "logPath": "/tmp/x.log",
    }))
    .unwrap();
    let run = store
        .command_as("system", |c, ctx| c.run_create(ctx, &p))
        .unwrap()
        .run
        .run;
    let s = StartedParams {
        id: run.id.clone(),
        pid: 1,
        pgid: 1,
        sid: 1,
        pid_start: "x".into(),
        daemon_epoch: 1,
        session_ref: Some(format!("sess-{}", run.id)),
    };
    store
        .command_as("system", |c, ctx| c.run_started(ctx, &s))
        .unwrap()
        .run
        .run
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// What the domains asked of the runs domain.
#[derive(Debug, Clone, PartialEq)]
pub enum RunCall {
    Start(crate::run_control::StartRunRequest),
    Stop(String),
    Send(String, String),
    Relay(String),
    Notify(String),
}

/// A `RunControl` that records calls; started runs become live rows in the store.
#[derive(Debug)]
pub struct FakeRuns {
    pub store: Arc<Store>,
    pub calls: std::sync::Mutex<Vec<RunCall>>,
}

impl FakeRuns {
    pub fn new(store: &Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            store: Arc::clone(store),
            calls: std::sync::Mutex::default(),
        })
    }
    pub fn calls(&self) -> Vec<RunCall> {
        self.calls.lock().unwrap().clone()
    }
    fn push(&self, c: RunCall) {
        self.calls.lock().unwrap().push(c);
    }
}

impl crate::run_control::RunControl for FakeRuns {
    fn start_run<'a>(
        &'a self,
        req: crate::run_control::StartRunRequest,
        _actor: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<captain_core::Run, captain_protocol::CaptainError>>
    {
        let role = req.role;
        let task = req.task_id.clone();
        self.push(RunCall::Start(req));
        let run = live_run(&self.store, task.as_deref(), role);
        Box::pin(async move { Ok(run) })
    }
    fn stop_run<'a>(
        &'a self,
        run_id: &'a str,
        _: crate::run_control::StopOptions,
    ) -> crate::domain::BoxFuture<'a, Result<captain_core::Run, captain_protocol::CaptainError>>
    {
        self.push(RunCall::Stop(run_id.to_owned()));
        let run = self.store.query(|c| c.run_get(run_id)).map(|r| r.run);
        Box::pin(async move { run })
    }
    fn send_to_run<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
        _: captain_adapters::Origin,
    ) -> crate::domain::BoxFuture<
        'a,
        Result<crate::run_control::SendOutcome, captain_protocol::CaptainError>,
    > {
        self.push(RunCall::Send(run_id.to_owned(), text.to_owned()));
        Box::pin(async { Ok(crate::run_control::SendOutcome::Delivered) })
    }
    fn is_awaiting_approval(&self, _: &str) -> bool {
        false
    }
    fn relay_to_captain<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<(), captain_protocol::CaptainError>> {
        self.push(RunCall::Relay(text.to_owned()));
        Box::pin(async { Ok(()) })
    }
    fn notify_captain<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<(), captain_protocol::CaptainError>> {
        self.push(RunCall::Notify(text.to_owned()));
        Box::pin(async { Ok(()) })
    }
}

/// A call as the user (or another caller) makes it.
pub fn call(rt: &Arc<Runtime>, caller: crate::caller::Caller) -> crate::domain::Call {
    crate::domain::Call {
        caller,
        opts: crate::domain::CallOptions::default(),
        cancel: tokio_util::sync::CancellationToken::new(),
        rt: Arc::clone(rt),
    }
}

/// Let spawned tasks run.
pub async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}
