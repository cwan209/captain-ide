//! The store as pages see it: one GPUI entity holding the cached [`Data`], updated by pushes from
//! [`Live`] (never polled), and the one way to call the daemon. Pages read `store.read(cx).data()`
//! in `render` and `cx.observe(&store, …)` to re-render; tests build a [`Store::fake`] instead.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use captain_client::{CallOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::{App, AppContext as _, Context, EventEmitter, Task};
use serde_json::{Value, json};

use super::live::{Live, RUNS_PAGE, Reply};
use super::model::{CheckNow, Data, Node, Run};
use crate::t;

/// Emitted after `data` changed (also notifies observers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed;

/// A recorded call of a fake store.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeCall {
    pub method: String,
    pub params: Value,
    pub confirmed: bool,
    pub dry_run: bool,
}

type Answer = Box<dyn FnMut(&str, &Value) -> Reply>;

#[derive(Default)]
struct Fake {
    calls: Vec<FakeCall>,
    answer: Option<Answer>,
    /// The methods whose answers a test sends itself ([`Store::hold`]).
    held: HashMap<String, async_channel::Receiver<Reply>>,
}

/// A task that the person is archiving.
struct Leaving {
    /// How often it had been restored by then; `None` while the list does not have it yet.
    restored: Option<u64>,
    /// What is under it stays: a merge moves that to another task first.
    alone: bool,
}

enum Backend {
    Live(Arc<Live>),
    Fake(Rc<RefCell<Fake>>),
}

pub struct Store {
    data: Data,
    /// Tasks whose own runs were read ([`Store::load_runs`]), and the count of run events then.
    runs_read: HashMap<String, u64>,
    /// The version of each task whose whole text is being read or was, and what came
    /// ([`Store::load_text`]).
    texts_read: HashMap<String, u64>,
    texts: HashMap<String, Node>,
    checking: HashMap<String, CheckNow>,
    between: HashSet<String>,
    /// The tasks the person archived here, until the list no longer has them.
    archiving: HashMap<String, Leaving>,
    backend: Backend,
    /// The daemon is there but answers nothing.
    silent: bool,
    _pump: Task<()>,
    _silence: Task<()>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<Changed> for Store {}

impl Store {
    /// Connects to captaind (socket from `env`, as capi finds it) and keeps `data` current.
    pub fn live(env: Env, cx: &mut Context<Self>) -> Self {
        let live = Arc::new(Live::start(env));
        let updates = live.updates.clone();
        let pump = cx.spawn(async move |this, cx| {
            while let Ok(data) = updates.recv().await {
                if this.update(cx, |s, cx| s.set_data(data, cx)).is_err() {
                    return;
                }
            }
        });
        let silent = live.silent.clone();
        let silence = cx.spawn(async move |this, cx| {
            while let Ok(on) = silent.recv().await {
                if this.update(cx, |s, cx| s.set_silent(on, cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            data: Data::default(),
            runs_read: HashMap::new(),
            texts_read: HashMap::new(),
            texts: HashMap::new(),
            checking: HashMap::new(),
            between: HashSet::new(),
            archiving: HashMap::new(),
            backend: Backend::Live(live),
            silent: false,
            _pump: pump,
            _silence: silence,
        }
    }

    /// A store with fixed data and no daemon: calls are recorded and answered `{}` unless
    /// [`Store::answer_with`] says otherwise. For headless tests and driver scripts.
    #[must_use]
    pub fn fake(data: Data) -> Self {
        Self {
            data,
            runs_read: HashMap::new(),
            texts_read: HashMap::new(),
            texts: HashMap::new(),
            checking: HashMap::new(),
            between: HashSet::new(),
            archiving: HashMap::new(),
            backend: Backend::Fake(Rc::default()),
            silent: false,
            _pump: Task::ready(()),
            _silence: Task::ready(()),
        }
    }

    /// False for a fake store: there is no daemon to attach a terminal to.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        matches!(self.backend, Backend::Live(_))
    }

    #[must_use]
    pub fn data(&self) -> &Data {
        &self.data
    }

    /// Whether the daemon is there but answers nothing.
    #[must_use]
    pub const fn silent(&self) -> bool {
        self.silent
    }

    pub fn set_silent(&mut self, silent: bool, cx: &mut Context<Self>) {
        self.silent = silent;
        cx.notify();
    }

    /// Reads the runs of `task` itself, for its page, when the newest runs may leave some out.
    /// Again after each run event: an older run changes too.
    pub fn load_runs(&mut self, task: &str, cx: &mut Context<Self>) {
        #[derive(serde::Deserialize)]
        struct Runs {
            items: Vec<Run>,
        }
        let bump = self.data.news("run");
        if self.data.runs.len() < RUNS_PAGE || self.runs_read.get(task) == Some(&bump) {
            return;
        }
        self.runs_read.insert(task.to_owned(), bump);
        let params = json!({"taskId": task, "limit": RUNS_PAGE});
        let reply = self.call("run.list", &params, &CallOptions::default(), cx);
        let task = task.to_owned();
        cx.spawn(async move |this, cx| {
            let runs = reply
                .await
                .ok()
                .and_then(|v| serde_json::from_value::<Runs>(v).ok());
            let _ = this.update(cx, |s, cx| {
                let Some(runs) = runs else {
                    // Read again at the next change.
                    s.runs_read.remove(&task);
                    return;
                };
                let mut data = s.data.clone();
                data.runs
                    .extend(runs.items.into_iter().map(|r| (r.id.clone(), r)));
                s.set_data(data, cx);
            });
        })
        .detach();
    }

    /// The task with its whole brief and acceptance; the list may hold only their start.
    pub fn read_task(&self, id: &str, cx: &App) -> Task<Result<Node, CaptainError>> {
        #[derive(serde::Deserialize)]
        struct Got {
            task: Node,
        }
        let reply = self.call("task.get", &json!({"id": id}), &CallOptions::default(), cx);
        cx.background_spawn(async move {
            serde_json::from_value::<Got>(reply.await?)
                .map(|g| g.task)
                .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("task.get: {e}")))
        })
    }

    /// Reads the whole texts of `task` for its page when the list holds only their start.
    pub fn load_text(&mut self, task: &str, cx: &mut Context<Self>) {
        let Some(version) = self
            .data
            .node(task)
            .filter(|n| n.text_cut)
            .map(|n| n.version)
        else {
            return;
        };
        if self.texts_read.get(task) == Some(&version) {
            return;
        }
        self.texts_read.insert(task.to_owned(), version);
        let reply = self.read_task(task, cx);
        let task = task.to_owned();
        cx.spawn(async move |this, cx| {
            let got = reply.await;
            let _ = this.update(cx, |s, cx| {
                let Ok(node) = got else {
                    // Read again at the next change.
                    s.texts_read.remove(&task);
                    return;
                };
                s.texts.insert(task, node);
                s.set_data(s.data.clone(), cx);
            });
        })
        .detach();
    }

    /// What the checks going on are at. The daemon's news says nothing about it.
    pub fn set_checking(&mut self, checking: HashMap<String, CheckNow>, cx: &mut Context<Self>) {
        if checking != self.checking {
            self.checking = checking;
            self.set_data(self.data.clone(), cx);
        }
    }

    /// The tasks between two steps: the daemon's state alone does not tell how long that lasts.
    pub fn set_between(&mut self, between: HashSet<String>, cx: &mut Context<Self>) {
        if between != self.between {
            self.between = between;
            self.set_data(self.data.clone(), cx);
        }
    }

    /// The person archives task `id`: it shows so at once, and until the list no longer has it. A
    /// list read before the daemon was done still has it, and would bring it back for a moment.
    pub fn archiving(&mut self, id: &str, cx: &mut Context<Self>) {
        self.leaving(id, false, cx);
    }

    /// As [`Store::archiving`], for a task whose subtasks go elsewhere first.
    pub fn archiving_alone(&mut self, id: &str, cx: &mut Context<Self>) {
        self.leaving(id, true, cx);
    }

    fn leaving(&mut self, id: &str, alone: bool, cx: &mut Context<Self>) {
        let restored = None;
        self.archiving
            .insert(id.to_owned(), Leaving { restored, alone });
        self.set_data(self.data.clone(), cx);
    }

    /// The daemon archived task `id`. One restored a moment ago may never have come into the list, so
    /// no list without it ends its mark.
    pub fn archived(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.archiving.get(id).is_some_and(|l| l.restored.is_none()) {
            self.archive_failed(id, cx);
        }
    }

    /// Task `id` was not archived after all: it is again what it was.
    pub fn archive_failed(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.archiving.remove(id).is_some() {
            self.set_data(self.data.clone(), cx);
        }
    }

    pub fn set_data(&mut self, mut data: Data, cx: &mut Context<Self>) {
        data.keep_runs(&self.data, &self.runs_read);
        data.fill_texts(&self.texts);
        data.checking.clone_from(&self.checking);
        data.between.clone_from(&self.between);
        self.archiving.retain(|id, l| {
            let restored = data.restored.get(id).copied().unwrap_or(0);
            if data.node(id).is_none() {
                return l.restored.is_none();
            }
            *l.restored.get_or_insert(restored) == restored
        });
        data.archiving.clear();
        data.archiving_alone.clear();
        for (id, l) in &self.archiving {
            data.archiving.insert(id.clone());
            if l.alone {
                data.archiving_alone.insert(id.clone());
            }
        }
        if data != self.data {
            self.data = data;
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// Calls a daemon method. `opts.confirmed` for stop/cancel/delete, `opts.dry_run` for the
    /// preview before a delete, as the TUI sends them. The result is not checked here: a page
    /// parses what it needs (external data, `unknown` until parsed).
    pub fn call(&self, method: &str, params: &Value, opts: &CallOptions, cx: &App) -> Task<Reply> {
        match &self.backend {
            Backend::Fake(fake) => {
                let mut f = fake.borrow_mut();
                f.calls.push(FakeCall {
                    method: method.to_owned(),
                    params: params.clone(),
                    confirmed: opts.confirmed,
                    dry_run: opts.dry_run,
                });
                if let Some(held) = f.held.get(method).cloned() {
                    return cx.background_spawn(async move {
                        held.recv().await.unwrap_or_else(|_| Err(lost()))
                    });
                }
                let reply = f.answer.as_mut().map_or_else(
                    || Ok(Value::Object(serde_json::Map::new())),
                    |a| a(method, params),
                );
                Task::ready(reply)
            }
            Backend::Live(live) => match live.call(method, params, opts) {
                Err(e) => Task::ready(Err(e)),
                // The reader thread answers on a std channel: wait for it off the UI thread.
                Ok(rx) => {
                    let live = Arc::clone(live);
                    cx.background_spawn(
                        async move { live.wait(&rx).unwrap_or_else(|| Err(lost())) },
                    )
                }
            },
        }
    }

    /// How a fake store answers calls from now on.
    pub fn answer_with(&mut self, answer: impl FnMut(&str, &Value) -> Reply + 'static) {
        if let Backend::Fake(f) = &self.backend {
            f.borrow_mut().answer = Some(Box::new(answer));
        }
    }

    /// From now on a fake store's calls of `method` wait for what is sent here; dropping the sender
    /// loses the connection.
    pub fn hold(&mut self, method: &str) -> async_channel::Sender<Reply> {
        let (answer, held) = async_channel::unbounded();
        if let Backend::Fake(f) = &self.backend {
            f.borrow_mut().held.insert(method.to_owned(), held);
        }
        answer
    }

    /// The calls a fake store received, oldest first (empty for a live one).
    #[must_use]
    pub fn fake_calls(&self) -> Vec<FakeCall> {
        match &self.backend {
            Backend::Fake(f) => f.borrow().calls.clone(),
            Backend::Live(_) => Vec::new(),
        }
    }
}

fn lost() -> CaptainError {
    CaptainError::new(
        ErrorCode::DaemonUnavailable,
        t!(
            "和 Quoll 后台的连接断了",
            "Lost the connection to the Quoll daemon"
        ),
    )
}
