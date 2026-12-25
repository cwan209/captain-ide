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
    set_intent_as(store, "user", id, intent)
}

pub fn set_intent_as(store: &Store, actor: &str, id: &str, intent: TaskIntent) -> Task {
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
        .command_as(actor, |c, ctx| c.task_update(ctx, &p))
        .unwrap()
        .task
}

/// `git` in `dir` with a fixed identity, panicking on failure.
pub fn sh_git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    // Under a git hook (pre-push runs these tests) GIT_DIR and friends point at the repository
    // being pushed: without this, `git init`/`commit` here rewrote the real one (core.bare=true,
    // an "init" commit on HEAD). The product's git runner strips them the same way.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    let out = cmd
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
    live_run_after(store, task_id, role, None)
}

/// The same, going on in the session of `from`.
fn live_run_after(
    store: &Store,
    task_id: Option<&str>,
    role: captain_core::RunRole,
    from: Option<&str>,
) -> captain_core::Run {
    use captain_core::domains::runs::{CreateRunParams, StartedParams};
    let p: CreateRunParams = serde_json::from_value(serde_json::json!({
        "taskId": task_id, "role": role, "adapter": "fake", "model": "haiku",
        "cwd": "/tmp", "runToken": format!("tok-{:032}", rand_suffix()), "logPath": "/tmp/x.log",
        "resumedFrom": from,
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
    /// Before the start that goes on from this run.
    Again(String),
    Stop(String),
    Send(String, String),
    Relay(String),
    Notify(String),
    StyleNote(String),
}

/// A `RunControl` that records calls; started runs become live rows in the store.
#[derive(Debug)]
pub struct FakeRuns {
    pub store: Arc<Store>,
    pub calls: std::sync::Mutex<Vec<RunCall>>,
    /// Each run has ended by itself before its start is answered.
    pub die_at_once: std::sync::atomic::AtomicBool,
    /// The run the person stopped themselves.
    pub stopped_by_person: std::sync::Mutex<Option<String>>,
}

impl FakeRuns {
    pub fn new(store: &Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            store: Arc::clone(store),
            calls: std::sync::Mutex::default(),
            die_at_once: false.into(),
            stopped_by_person: std::sync::Mutex::default(),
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
    fn take_up_again<'a>(
        &'a self,
        prev: &'a str,
        req: crate::run_control::StartRunRequest,
    ) -> crate::domain::BoxFuture<'a, Result<captain_core::Run, captain_protocol::CaptainError>>
    {
        self.push(RunCall::Again(prev.to_owned()));
        self.start_run(req, "system")
    }

    fn stopped_by_person(&self, run_id: &str) -> bool {
        self.stopped_by_person.lock().unwrap().as_deref() == Some(run_id)
    }
    fn start_run<'a>(
        &'a self,
        req: crate::run_control::StartRunRequest,
        _actor: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<captain_core::Run, captain_protocol::CaptainError>>
    {
        let role = req.role;
        let task = req.task_id.clone();
        let from = req.resume.as_ref().map(|r| r.from.clone());
        self.push(RunCall::Start(req));
        if let Some(Err(taken)) = task
            .as_deref()
            .map(|t| self.store.query(|c| c.check_role_free(t, role, false)))
        {
            return Box::pin(async { Err(taken) });
        }
        let mut run = live_run_after(&self.store, task.as_deref(), role, from.as_deref());
        if self.die_at_once.load(std::sync::atomic::Ordering::Relaxed) {
            let p = captain_core::domains::runs::TransitionParams {
                id: run.id.clone(),
                to: captain_core::RunState::Exited,
                confidence: captain_core::Confidence::Certain,
                signal: None,
                exit_code: Some(Some(127)),
            };
            let ended = self
                .store
                .command_as("system", |c, ctx| c.run_transition(ctx, &p));
            run = ended.unwrap().run.run;
        }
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
    fn style_note_captain(&self, _: &str, text: &str) {
        self.push(RunCall::StyleNote(text.to_owned()));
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

/// The task domains over a real store and a temporary workspace repository, called through the
/// dispatcher (params, permissions and result checked against the snapshot).
#[allow(dead_code)] // kept alive for the tempdir and for later tests
pub struct Harness {
    pub dir: tempfile::TempDir,
    pub ws: std::path::PathBuf,
    pub rt: Arc<Runtime>,
    pub store: Arc<Store>,
    pub runs: Arc<FakeRuns>,
    pub domains: crate::domains::wiring::TaskDomains,
    pub dispatcher: crate::dispatch::Dispatcher,
}

impl Harness {
    /// `repo`: the workspace is a git repository.
    pub async fn new(repo: bool) -> Self {
        Self::build(repo, false, &[]).await
    }

    /// A git workspace and extra environment variables, such as a feature flag.
    pub async fn with_vars(vars: &[(&str, &str)]) -> Self {
        Self::build(true, false, vars).await
    }

    /// The workspace set inside Captain's home, a mistake the daemon must not build on.
    pub async fn workspace_in_home() -> Self {
        Self::build(false, true, &[]).await
    }

    async fn build(repo: bool, in_home: bool, vars: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ws = if in_home {
            dir.path().join("home").join("ws")
        } else {
            dir.path().join("ws")
        };
        if repo {
            init_repo(&ws);
        } else {
            std::fs::create_dir_all(&ws).unwrap();
        }
        let home = dir.path().join("home");
        let mut all = vec![("CAPTAIN_WORKSPACE", ws.to_str().unwrap())];
        all.extend_from_slice(vars);
        let rt = runtime_with(&home, &all);
        let store = store(&rt);
        rt.plug_scope(Arc::clone(&store) as _).unwrap();
        let runs = FakeRuns::new(&store);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let domains = crate::domains::wiring::TaskDomains::build(
            &rt,
            &store,
            crate::domains::system::AgentLimits::default(),
        );
        let mut reg = crate::domain::Registry::default();
        for d in domains.domains() {
            reg.begin(d.name());
            Arc::clone(&d).register(&mut reg).unwrap();
            d.start().await.unwrap();
        }
        rt.set_phase(crate::runtime::Phase::Ready);
        let dispatcher = crate::dispatch::Dispatcher::new(Arc::clone(&rt), Arc::new(reg));
        Self {
            dir,
            ws,
            rt,
            store,
            runs,
            domains,
            dispatcher,
        }
    }

    pub async fn call_as(
        &self,
        caller: &crate::caller::Caller,
        method: &str,
        params: serde_json::Value,
        opts: crate::domain::CallOptions,
    ) -> Result<serde_json::Value, captain_protocol::ErrorBody> {
        self.dispatcher
            .dispatch(
                caller,
                method,
                params,
                opts,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    }

    /// As the user, confirmed.
    pub async fn user(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, captain_protocol::ErrorBody> {
        let opts = crate::domain::CallOptions {
            confirmed: true,
            ..Default::default()
        };
        self.call_as(&crate::caller::Caller::user(), method, params, opts)
            .await
    }

    pub async fn ok(&self, method: &str, params: serde_json::Value) -> serde_json::Value {
        match self.user(method, params.clone()).await {
            Ok(v) => v,
            Err(e) => panic!("{method} {params}: {e:?}"),
        }
    }

    /// A caller that is a live run of `role` on `task_id`.
    pub fn agent(
        &self,
        role: captain_core::RunRole,
        task_id: Option<&str>,
    ) -> crate::caller::Caller {
        let run = live_run(&self.store, task_id, role);
        let kind = match role {
            captain_core::RunRole::Captain => captain_protocol::Role::Captain,
            captain_core::RunRole::Leader => captain_protocol::Role::Leader,
            captain_core::RunRole::Worker => captain_protocol::Role::Worker,
            captain_core::RunRole::Verifier => captain_protocol::Role::Verifier,
        };
        crate::caller::Caller {
            token: None,
            actor: if kind == captain_protocol::Role::Captain {
                "captain".into()
            } else {
                format!("run:{}", run.id)
            },
            kind,
            run: Some(crate::caller::CallerRun {
                id: run.id,
                role: kind,
                task_id: task_id.map(str::to_owned),
                trial_id: None,
            }),
        }
    }
}
