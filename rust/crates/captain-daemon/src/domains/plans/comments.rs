//! Sends the person's plan comments to whoever can act on them (§5.5 `route_to`; design: to the
//! owner or leader, not always Captain). A draft task is its planner's: the leader writing the
//! tree's plan, else Captain (it drafted the plan); an
//! approved one goes to its live worker, else the nearest live leader, else Captain. Only the
//! person's comments are sent: agents' replies and a plan check's findings are for the person to
//! read.
//!
//! Pending batches live in memory: a daemon restart drops at most one batch, which still shows in
//! the tree's open threads and is listed again when the plan is sent back.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::comments::ThreadIdParams;
use captain_core::{
    CommentField, CommentListParams, CommentThread, CommentThreadState, Core, RunRole, TaskPhase,
};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use super::planner;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::asks::Asks;
use crate::domains::code_comments;
use crate::events::Committed;
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

const DEFAULT_BATCH_MS: u64 = 8000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Captain,
    Run(String),
    /// The agent a comment on the diff is for, also after its run ended.
    Code(String),
}

impl Target {
    fn key(&self) -> String {
        match self {
            Self::Captain => "captain".into(),
            Self::Run(id) => id.clone(),
            // Apart from plan comments to the same run: the message says something else.
            Self::Code(id) => format!("code:{id}"),
        }
    }
}

/// One thing the person said: a new thread or a reply in one.
#[derive(Debug, Clone)]
struct Item {
    task_id: String,
    thread_id: String,
    body: String,
    is_reply: bool,
}

#[derive(Debug)]
struct Batch {
    target: Target,
    items: Vec<Item>,
    /// Bumped by every new item: only the newest timer sends, so five comments in a row make one
    /// message.
    generation: u64,
}

#[derive(Debug, Default)]
struct State {
    pending: HashMap<String, Batch>,
    sub: Option<Subscription>,
    worker: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Debug)]
pub struct CommentRouting {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    asks: Arc<Asks>,
    batch: Duration,
    state: Mutex<State>,
}

impl CommentRouting {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, asks: Arc<Asks>) -> Arc<Self> {
        let ms = rt
            .config
            .test_ms("CAPTAIN_TEST_COMMENT_BATCH_MS")
            .unwrap_or(DEFAULT_BATCH_MS);
        Arc::new(Self {
            rt,
            store,
            asks,
            batch: Duration::from_millis(ms),
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send every pending batch now (tests; and before a plan goes back to Captain).
    pub async fn flush(&self) {
        let keys: Vec<String> = self.lock().pending.keys().cloned().collect();
        for k in keys {
            self.send(&k, None).await;
        }
    }

    /// A plan sent back lists its open threads itself: drop what is still waiting on that tree for
    /// its writer (`leader`'s run, or Captain), so the same comment does not arrive twice (Mac mini
    /// 12/17; a leader got it twice, exploratory test 12/23).
    pub fn discard_for(&self, root_id: &str, leader: Option<&str>) {
        let key = leader.unwrap_or("captain");
        let Some(items) = self.lock().pending.get(key).map(|b| b.items.clone()) else {
            return;
        };
        let drop: std::collections::HashSet<String> = items
            .iter()
            .filter(|it| {
                self.store
                    .query(|c| c.comment_get(&it.thread_id))
                    .ok()
                    .flatten()
                    .is_some_and(|t| t.root_id == root_id)
            })
            .map(|it| it.thread_id.clone())
            .collect();
        let mut st = self.lock();
        if let Some(batch) = st.pending.get_mut(key) {
            batch.items.retain(|it| !drop.contains(&it.thread_id));
            if batch.items.is_empty() {
                st.pending.remove(key);
            }
        }
    }

    /// A plan approved with open threads hands them to its agents: each travels in its task's brief
    /// (core `task_brief`, "## Open comments"). Drops what still waits for Captain on that tree and
    /// returns a line telling Captain to leave them, or Captain and the leader both answer the
    /// same comments (#663). Empty when nothing is open.
    pub fn hand_over(&self, root_id: &str) -> String {
        self.discard_for(root_id, None);
        let threads = self
            .store
            .query(|c| {
                c.comment_list(&CommentListParams {
                    root_id: Some(root_id.to_owned()),
                    state: Some(CommentThreadState::Open),
                    ..CommentListParams::default()
                })
            })
            .unwrap_or_default();
        let (settled, open): (Vec<_>, Vec<_>) =
            threads.into_iter().partition(CommentThread::passed_over);
        // The person approved with these in view: left open, they looked like comments of the
        // person's that nobody answered (real-Claude day, 12/23).
        for t in settled {
            let p = ThreadIdParams { thread_id: t.id };
            if let Err(err) = self
                .store
                .command_as("system", |c, ctx| c.comment_resolve(ctx, &p))
            {
                tracing::warn!(thread = p.thread_id, error = %err, "could not settle a plan check finding");
            }
        }
        let open = open.len();
        if open == 0 {
            return String::new();
        }
        format!(
            " Its {open} open comment thread(s) now go to the agents that run their tasks, in each task's brief: \
             do not reply to, resolve or act on them yourself, and stop any work you began on them."
        )
    }

    /// Bus listener, under the store lock: only picks the person's comments out of the batch.
    fn collect(batch: &Committed) -> Vec<Item> {
        batch
            .0
            .iter()
            .filter_map(|e| {
                let j = &e.json;
                if j.get("actor").and_then(|v| v.as_str()) != Some("user") {
                    return None;
                }
                let kind = j.get("type").and_then(|v| v.as_str())?;
                if kind != "comment.added" && kind != "comment.replied" {
                    return None;
                }
                let payload = j.get("payload")?;
                // `comment.review` sends those itself, as one message.
                if payload.pointer("/thread/field").and_then(|f| f.as_str()) == Some("code") {
                    return None;
                }
                let thread_id = payload.get("threadId")?.as_str()?.to_owned();
                let body = payload
                    .get("comment")
                    .and_then(|c| c.get("body"))
                    .and_then(|b| b.as_str())
                    .unwrap_or_default()
                    .to_owned();
                Some(Item {
                    task_id: e.entity_id.clone(),
                    thread_id,
                    body,
                    is_reply: kind == "comment.replied",
                })
            })
            .collect()
    }

    fn enqueue(self: &Arc<Self>, item: Item) {
        let target = match self.target_of(&item) {
            Ok(Some(t)) => t,
            // In the brief of the task's next agent.
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(thread = item.thread_id, error = %err, "could not route a comment");
                return;
            }
        };
        let key = target.key();
        let generation = {
            let mut st = self.lock();
            let batch = st.pending.entry(key.clone()).or_insert_with(|| Batch {
                target,
                items: Vec::new(),
                generation: 0,
            });
            batch.items.push(item);
            batch.generation += 1;
            batch.generation
        };
        let me = Arc::clone(self);
        let wait = self.batch;
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            me.send(&key, Some(generation)).await;
        });
    }

    fn target_of(&self, item: &Item) -> Result<Option<Target>, CaptainError> {
        let on_code = self.store.query(|c| c.comment_get(&item.thread_id))?;
        if on_code.is_some_and(|t| t.field == CommentField::Code) {
            let run = self
                .store
                .query(|c| code_comments::agent(c, &item.task_id))?;
            return Ok(run.map(|r| Target::Code(r.id)));
        }
        self.target_for(&item.task_id).map(Some)
    }

    fn target_for(&self, task_id: &str) -> Result<Target, CaptainError> {
        let worker = self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let Some(node) = nodes.get(task_id) else {
                return Ok(Some(Target::Captain));
            };
            if node.task.phase == TaskPhase::Draft {
                return Ok(Some(
                    planner(c, task_id)?.map_or(Target::Captain, Target::Run),
                ));
            }
            if let Some(run_id) = &node.current_run_id {
                let run = c.run_get(run_id)?.run;
                if run.role == RunRole::Worker && run.state.is_live() {
                    return Ok(Some(Target::Run(run.id)));
                }
            }
            Ok(None)
        })?;
        if let Some(t) = worker {
            return Ok(t);
        }
        Ok(self
            .asks
            .leader_for(task_id)?
            .map_or(Target::Captain, |l| Target::Run(l.id)))
    }

    /// Sends a batch; with `generation`, only if no item came after the timer was set.
    async fn send(&self, key: &str, generation: Option<u64>) {
        let batch = {
            let mut st = self.lock();
            match (st.pending.get(key), generation) {
                (None, _) => return,
                (Some(b), Some(g)) if b.generation != g => return,
                _ => {}
            }
            st.pending.remove(key)
        };
        let Some(batch) = batch else { return };
        let on_code = matches!(batch.target, Target::Code(_));
        let text = match self.store.query(|c| {
            Ok(if on_code {
                code_replies(c, &batch.items)
            } else {
                message(c, &batch.items)
            })
        }) {
            Ok(Some(t)) => t,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(to = key, error = %err, "could not build plan comments");
                return;
            }
        };
        let words: Vec<&str> = batch.items.iter().map(|it| it.body.as_str()).collect();
        self.deliver(&batch.target, key, &text, &words.join("\n"))
            .await;
    }

    async fn deliver(&self, target: &Target, key: &str, text: &str, words: &str) {
        let rc = self.rt.run_control();
        let sent = match target {
            Target::Captain => rc.relay_to_captain(text).await,
            Target::Run(id) => rc.send_to_run(id, text, Origin::User).await.map(|_| ()),
            Target::Code(id) => rc
                .write_to_agent(id, text, words, Origin::User)
                .await
                .map(|_| ()),
        };
        let Err(err) = sent else { return };
        tracing::warn!(to = key, error = %err, "could not deliver plan comments");
        // The run ended between comment and delivery: Captain picks it up instead of nobody.
        if !matches!(target, Target::Captain)
            && let Err(e) = rc.relay_to_captain(text).await
        {
            tracing::warn!(error = %e, "could not tell Captain about plan comments");
        }
    }
}

fn code_replies(core: &Core, items: &[Item]) -> Option<String> {
    let said: Vec<(CommentThread, &str)> = items
        .iter()
        .filter_map(|it| Some((core.comment_get(&it.thread_id).ok()??, it.body.as_str())))
        .collect();
    let task = core.task_get(&items.first()?.task_id).ok()?.task.task;
    (!said.is_empty()).then(|| code_comments::message(&task, &said, true))
}

fn message(core: &Core, items: &[Item]) -> Option<String> {
    let mut threads: HashMap<String, CommentThread> = HashMap::new();
    let mut lines: Vec<String> = Vec::new();
    for it in items {
        // A thread's task may be deleted while the batch waits: the thread is still there, orphaned.
        let t = match threads.get(&it.thread_id) {
            Some(t) => t.clone(),
            None => match core.comment_get(&it.thread_id) {
                Ok(Some(t)) => t,
                _ => continue,
            },
        };
        threads.insert(it.thread_id.clone(), t.clone());
        let where_ = describe(core, &t);
        let id = short_id(&t.id);
        lines.push(String::new());
        lines.push(if it.is_reply {
            format!("• Reply in {id} ({where_}):")
        } else {
            format!("• New comment {id} on {where_}:")
        });
        if !t.quote.is_empty() && !it.is_reply {
            lines.push(format!("  > {}", t.quote.replace('\n', "\n  > ")));
        }
        lines.push(format!("  {}", it.body.replace('\n', "\n  ")));
    }
    if lines.is_empty() {
        return None;
    }
    let mut out = vec!["[plan comments] The user commented on the plan:".to_owned()];
    out.extend(lines);
    out.push(String::new());
    out.push(
        "Act on each: change the task or plan as asked (capi task set / task new / task move / plan prose), \
         then answer in its thread with what you changed (capi comment reply <id> --body \"...\") and resolve it \
         (capi comment resolve <id>). If you disagree or need more, reply and leave it open."
            .to_owned(),
    );
    Some(out.join("\n"))
}

fn describe(core: &Core, t: &CommentThread) -> String {
    let node = core
        .task_nodes()
        .ok()
        .and_then(|mut n| n.remove(&t.task_id));
    let name = node.map_or_else(
        || format!("deleted task {}", short_id(&t.task_id)),
        |n| format!("\"{}\" ({})", n.task.title, short_id(&t.task_id)),
    );
    match t.field {
        CommentField::Node => name,
        CommentField::PlanProse => format!("{name} · plan prose"),
        f => format!("{name} · {}", f.as_str()),
    }
}

impl Domain for CommentRouting {
    fn name(&self) -> &'static str {
        "plan-comments"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        // A channel keeps the person's comments in order: the listener runs under the store lock
        // and may not read it, the worker reads it once the lock is free.
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<Item>>();
        let sub = self.rt.bus.on(move |b: &Committed| {
            let items = Self::collect(b);
            if !items.is_empty() {
                let _ = tx.send(items);
            }
        });
        let me = Arc::clone(&self);
        let worker = tokio::spawn(async move {
            while let Some(items) = rx.recv().await {
                for it in items {
                    me.enqueue(it);
                }
            }
        });
        let mut st = self.lock();
        st.sub = Some(sub);
        st.worker = Some(worker);
        drop(st);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        st.sub = None;
        if let Some(w) = st.worker.take() {
            w.abort();
        }
        st.pending.clear();
        drop(st);
        Box::pin(async {})
    }
}
