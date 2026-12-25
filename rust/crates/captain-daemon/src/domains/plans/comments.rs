//! Sends the person's plan comments to whoever can act on them (§5.5 `route_to`; design: to the
//! owner or leader, not always Captain). A draft task is its planner's: the leader writing the
//! tree's plan, resumed if its run ended, else Captain (it drafted the plan); an
//! approved one goes to its live worker, else the nearest live leader, else Captain. Only the
//! person's comments are sent: agents' replies and a plan check's findings are for the person to
//! read.
//!
//! Pending batches live in memory. `comments-heard.json` says which comments were dealt with, so the
//! next daemon sends what this one did not get to: a comment on work under way was never told to
//! its agent when Captain restarted within the batch window (exploratory C15, 12/23).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::comments::ThreadIdParams;
use captain_core::{
    CommentField, CommentListParams, CommentThread, CommentThreadState, Core, RunRole, TaskPhase,
};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use super::{ended_planner, planner};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::asks::Asks;
use crate::domains::code_comments;
use crate::domains::heard::{Heard, agents_are_back, since};
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

/// Each comment goes out at once: the person wants to be answered while they read on (Luke 12/24;
/// a plan under review used to wait a minute for their next one). An agent at work takes it up in
/// the turn it is in. The moment is for several sent together.
const BATCH_MS: u64 = 1000;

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
pub(super) struct Item {
    task_id: String,
    thread_id: String,
    body: String,
    is_reply: bool,
    /// Its event.
    seq: u64,
}

#[derive(Debug)]
struct Batch {
    target: Target,
    items: Vec<Item>,
    /// Its run was at work when the person commented. To a stopped one, a comment says "go on".
    to_live: bool,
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
    heard: Heard,
    state: Mutex<State>,
}

impl CommentRouting {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, asks: Arc<Asks>) -> Arc<Self> {
        let test = rt.config.test_ms("CAPTAIN_TEST_COMMENT_BATCH_MS");
        let batch = Duration::from_millis(test.unwrap_or(BATCH_MS));
        let heard = Heard::named(&rt.config.home, "comments-heard.json");
        Arc::new(Self {
            rt,
            heard,
            store,
            asks,
            batch,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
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
            let (gone, kept) = std::mem::take(&mut batch.items)
                .into_iter()
                .partition(|it| drop.contains(&it.thread_id));
            batch.items = kept;
            self.dealt_with(&gone);
            if batch.items.is_empty() {
                st.pending.remove(key);
            }
        }
    }

    /// The plan `root_id` was approved: its leader is told now what still waits, not when the work
    /// it is about has long begun.
    pub async fn no_more_waiting(&self, root_id: &str) {
        let waiting: Vec<(String, Vec<Item>)> = {
            let st = self.lock();
            let all = st.pending.iter();
            all.map(|(k, b)| (k.clone(), b.items.clone())).collect()
        };
        let of_root = |it: &Item| {
            let thread = self.store.query(|c| c.comment_get(&it.thread_id));
            thread.ok().flatten().is_some_and(|t| t.root_id == root_id)
        };
        for (key, items) in waiting {
            if items.iter().any(of_root) {
                self.send(&key, None).await;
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
                    seq: e.seq,
                })
            })
            .collect()
    }

    fn enqueue(self: &Arc<Self>, item: Item) {
        let target = match self.target_of(&item) {
            Ok(Some(t)) => t,
            // In the brief of the task's next agent.
            Ok(None) => return self.dealt_with(&[item]),
            Err(err) => {
                tracing::warn!(thread = item.thread_id, error = %err, "could not route a comment");
                return self.dealt_with(&[item]);
            }
        };
        let key = target.key();
        let to_live = matches!(&target, Target::Run(id) if !self.has_ended(id));
        let generation = {
            let mut st = self.lock();
            let batch = st.pending.entry(key.clone()).or_insert_with(|| Batch {
                target,
                items: Vec::new(),
                to_live,
                generation: 0,
            });
            batch.items.push(item);
            batch.generation += 1;
            batch.generation
        };
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(me.batch).await;
            me.send(&key, Some(generation)).await;
        });
    }

    /// Not while the daemon stops: it is refused its store and agents, and the next one tries again.
    fn dealt_with(&self, items: &[Item]) {
        if !self.rt.shutdown.is_cancelled() {
            for it in items {
                self.heard.saved(it.seq);
            }
        }
    }

    /// The person's comments that the last daemon did not get to.
    pub(super) fn unheard(&self) -> Result<Vec<Item>, CaptainError> {
        let head = self.store.query(Core::last_seq)?;
        let items = match self.heard.before {
            Some(mark) => Self::collect(&since(&self.store, mark, "task")?),
            // The first start with this mark: nobody knows what became of older ones.
            None => Vec::new(),
        };
        for it in &items {
            self.heard.begin(it.seq);
        }
        self.heard.saved(u64::try_from(head).unwrap_or(0));
        Ok(items)
    }

    async fn catch_up(self: Arc<Self>, items: Vec<Item>) {
        if !agents_are_back(&self.rt, &self.store).await {
            return;
        }
        for it in items {
            // Closed, or an agent had it and answered before its last daemon could note that.
            let waits = self.store.query(|c| c.comment_get(&it.thread_id));
            let waits = waits.ok().flatten().is_some_and(|t| {
                t.state == CommentThreadState::Open
                    && t.comments.last().is_some_and(|c| c.author == "user")
            });
            if waits {
                self.enqueue(it);
            } else {
                self.dealt_with(&[it]);
            }
        }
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
                let writer = match planner(c, task_id)? {
                    Some(run) => Some(run),
                    None => ended_planner(c, task_id)?,
                };
                return Ok(Some(writer.map_or(Target::Captain, Target::Run)));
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
            Ok(None) => return self.dealt_with(&batch.items),
            Err(err) => {
                tracing::warn!(to = key, error = %err, "could not build plan comments");
                return self.dealt_with(&batch.items);
            }
        };
        // They commented and then stopped the leader: that is no wish to have it go on.
        if let Target::Run(id) = &batch.target
            && batch.to_live
            && self.has_ended(id)
            && self.rt.run_control().keep_for_go_on(id, &text)
        {
            return self.dealt_with(&batch.items);
        }
        let words: Vec<&str> = batch.items.iter().map(|it| it.body.as_str()).collect();
        let target = self.target_now(&batch);
        self.deliver(&target, key, &text, &words.join("\n")).await;
        self.dealt_with(&batch.items);
    }

    /// Who a batch is for as it goes out. The agent it was for may have been started over since: after
    /// a restart whose resume failed, the person's comment went to Captain (12/23).
    fn target_now(&self, batch: &Batch) -> Target {
        let gone = match &batch.target {
            Target::Code(_) => false,
            Target::Captain => true,
            Target::Run(id) => self.has_ended(id),
        };
        let now = batch.items.first().filter(|_| gone);
        now.and_then(|it| self.target_for(&it.task_id).ok())
            .unwrap_or_else(|| batch.target.clone())
    }

    fn has_ended(&self, run: &str) -> bool {
        let run = self.store.query(|c| c.run_get(run));
        !run.is_ok_and(|r| r.run.state.is_live())
    }

    async fn deliver(&self, target: &Target, key: &str, text: &str, words: &str) {
        let rc = self.rt.run_control();
        let sent = match target {
            Target::Captain => rc.relay_to_captain(text).await,
            Target::Run(id) if self.has_ended(id) => rc
                .write_to_agent(id, text, words, Origin::User)
                .await
                .map(|_| ()),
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
            tracing::warn!(error = %e, "could not tell Quoll about plan comments");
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
    if threads.values().any(|t| t.field == CommentField::Mockup) {
        out.push(
            "What they say about the mockup, change in the mockup (its file: capi plan mockup-file <task>), with \
             the tasks it concerns; set it again (capi plan mockup) and submit the plan again."
                .to_owned(),
        );
    }
    Some(out.join("\n"))
}

fn describe(core: &Core, t: &CommentThread) -> String {
    let nodes = core.task_nodes().unwrap_or_default();
    let node = nodes.get(&t.task_id).cloned();
    // The Plan page's comment on the plan as a whole (Luke 12/24), not on the top task's own text.
    let whole = node.as_ref().is_some_and(|n| {
        n.task.parent_id.is_none()
            && (n.task.phase == TaskPhase::Draft
                || nodes
                    .values()
                    .any(|c| c.task.parent_id.as_ref() == Some(&t.task_id)))
    });
    let name = node.map_or_else(
        || format!("deleted task {}", short_id(&t.task_id)),
        |n| format!("\"{}\" ({})", n.task.title, short_id(&t.task_id)),
    );
    match t.field {
        CommentField::Node if whole => format!("the whole plan of {name}"),
        CommentField::Node => name,
        CommentField::Mockup => {
            (t.spot.as_ref()).map_or_else(|| "the mockup".into(), ToString::to_string)
        }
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
        let listener = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| {
            let items = Self::collect(b);
            if !items.is_empty() {
                for it in &items {
                    listener.heard.begin(it.seq);
                }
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
        match self.unheard() {
            Ok(items) if items.is_empty() => {}
            Ok(items) => drop(tokio::spawn(Arc::clone(&self).catch_up(items))),
            Err(e) => tracing::warn!(error = %e, "could not look for comments nobody was told"),
        }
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
