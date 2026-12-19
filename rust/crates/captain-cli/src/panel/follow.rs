//! Panes bound to a place, not a run (V2-RUST §4.3): `capi panel captain` and
//! `capi panel agent <task>` show whichever run works there now, and move on by themselves when it
//! ends or is replaced (rotation, resume, rerun).
//!
//! In a main task's window the agent pane shows the node selected on the task page, not only the
//! root: the page names it with [`point_at`] and the pane switches within a moment (TS TUI showed
//! the selected node's terminal; a subtask's permission dialog is answered there). With nothing
//! live there either, the node's last ended run shows as a read-only replay ([`replay`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::app::connect;
use crate::local::attach::{End, Heard, Tty, Typed};

mod replay;
mod stream;

#[derive(Debug, Clone)]
pub enum Place {
    Captain,
    Agent(String),
}

/// The run that a place shows now, or why there is none.
fn current_run(env: &Env, place: &Place) -> Result<Result<String, String>, CaptainError> {
    let conn = connect(env)?;
    let none = CallOptions::default();
    match place {
        Place::Captain => {
            let status = conn.call("captain.status", &json!({}), &none)?;
            let live = status.get("mode").and_then(Value::as_str) == Some("terminal");
            let run = status
                .get("run")
                .and_then(|r| r.get("id"))
                .and_then(Value::as_str);
            if let Some(why) = status.get("run").and_then(trust_wait) {
                return Ok(Err(why));
            }
            if let (true, Some(id)) = (live, run) {
                return Ok(Ok(id.to_owned()));
            }
            // The TS daemon starts Captain headless; its pane wants the real terminal.
            let r = conn.call("captain.terminal", &json!({"on": true}), &none)?;
            Ok(r.get("run")
                .and_then(|r| r.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| "Captain 还没起来".to_owned()))
        }
        Place::Agent(root) => {
            let task = pointed(env, root);
            // A tab pinned the pane to one run (a trial variant's): that run, live or replayed.
            if is_run(&task) {
                return Ok(if alive(&conn, &task)? {
                    Ok(task)
                } else {
                    Err(NO_AGENT.to_owned())
                });
            }
            if let Some(run) = live_run(&conn, &task)? {
                return Ok(Ok(run));
            }
            // A node with nothing running shows its main task's terminal: the lead is who works
            // on it next, and a blank pane reads as broken.
            if task != *root
                && let Some(run) = live_run(&conn, root)?
            {
                return Ok(Ok(run));
            }
            // No title: the page beside it names the node, and a second copy of a title on screen
            // only confuses (a click aimed at the tree row could land here).
            Ok(Err(NO_AGENT.to_owned()))
        }
    }
}

/// The run with a task's terminal now: its current run, else its leader, whichever still lives
/// (a parent's leader works while its children do). A run that ended, stopped from the menu say,
/// has no terminal to attach to: its socket is gone.
fn live_run(conn: &Connection, task: &str) -> Result<Option<String>, CaptainError> {
    let none = CallOptions::default();
    let t = conn.call("task.get", &json!({"id": task}), &none)?;
    let t = t.get("task").cloned().unwrap_or(Value::Null);
    for field in ["currentRunId", "leaderRunId"] {
        if let Some(run) = t.get(field).and_then(Value::as_str)
            && alive(conn, run)?
        {
            return Ok(Some(run.to_owned()));
        }
    }
    Ok(None)
}

fn alive(conn: &Connection, run: &str) -> Result<bool, CaptainError> {
    let r = conn.call("run.get", &json!({"id": run}), &CallOptions::default())?;
    Ok(r.get("run")
        .and_then(|r| r.get("endedAt"))
        .is_none_or(Value::is_null))
}

/// What the agent pane says when nothing runs on the node or its main task.
const NO_AGENT: &str = "选中的节点现在没有 agent 在跑。";

/// Starts an agent on `task` with `text` as its first message: talking to a task with nobody on
/// it starts somebody (Luke 12/19).
fn start_agent(env: &Env, task: &str, text: &str) -> Result<(), CaptainError> {
    let conn = connect(env)?;
    let none = CallOptions::default();
    let r = conn.call("run.start", &json!({"taskId": task}), &none)?;
    let run = r
        .get("run")
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !text.is_empty() && !run.is_empty() {
        // Queued while it starts up.
        conn.call("run.send", &json!({"id": run, "text": text}), &none)?;
    }
    Ok(())
}

/// The placeholder with a line to talk to the task. `None` once input closed; `Some(true)` when an
/// agent was started or the pane should look again now.
fn compose(env: &Env, tty: &Tty, root: &str, why: &str, line: &mut String) -> Option<bool> {
    let task = pointed(env, root);
    let mut note = String::new();
    loop {
        Tty::message(&format!(
            "{why}\r\n\r\n在这里打字，⏎ 给它起一个 agent，你的话是它的第一条消息。\r\n{note}\r\n> {line}"
        ));
        match tty.typed(Duration::from_secs(2), line) {
            Typed::Changed => {}
            Typed::Quiet => return Some(false),
            Typed::Retarget => {
                line.clear();
                return Some(true);
            }
            Typed::Eof => return None,
            Typed::Line(text) => match start_agent(env, &task, text.trim()) {
                Ok(()) => return Some(true),
                Err(e) => {
                    note = format!("起不了 agent：{}", e.body.message);
                    *line = text;
                }
            },
        }
    }
}

fn pointer(env: &Env, root: &str) -> PathBuf {
    env.captain_home().join("mux").join("sel").join(root)
}

/// Point the agent pane of `root`'s window at `node` (the page's selection).
pub fn point_at(env: &Env, root: &str, node: &str) {
    let path = pointer(env, root);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Write then rename: the pane never reads half an id.
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, node).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// The node the agent pane of `root` shows: the page's selection, else the root.
fn pointed(env: &Env, root: &str) -> String {
    std::fs::read_to_string(pointer(env, root))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| root.to_owned())
}

/// The pane with nothing live: the node's (or pinned run's) last ended run as a read-only
/// replay (§5.3), else the prompt to start an agent. Same answers as `compose`.
fn ended(
    env: &Env,
    tty: &Tty,
    place: &Place,
    root: &str,
    why: &str,
    line: &mut String,
) -> Option<bool> {
    // A node whose runs all ended shows the last one, read-only (§5.3).
    let target = pointed(env, root);
    let pinned = is_run(&target);
    let (task, ended) = if pinned {
        connect(env)
            .and_then(|c| replay::ended_run(&c, &target))
            .ok()
            .flatten()
            .map_or_else(|| (root.to_owned(), None), |(t, p)| (t, Some(p)))
    } else {
        let ended = connect(env)
            .and_then(|c| replay::last_ended(&c, &target))
            .ok()
            .flatten();
        (target, ended)
    };
    let nothing_live = || matches!(current_run(env, place), Ok(Err(w)) if w == NO_AGENT);
    match ended {
        Some(run) => replay::show(env, tty, &task, &run, pinned, line, &nothing_live),
        None => compose(env, tty, root, why, line),
    }
}

/// The page points the pane at a run rather than a node (a trial variant's, from the trial tab).
fn is_run(target: &str) -> bool {
    target.starts_with("r_")
}

/// How often the agent pane looks at where the page points it.
const POINTER_POLL: Duration = Duration::from_millis(200);

/// Claude refuses to start in a folder nobody trusted, and the daemon only trusts folders it
/// made: Captain then waits, queued, on an ask to the person (L3). Saying so beats a retry loop.
fn trust_wait(run: &Value) -> Option<String> {
    let queued = run.get("state").and_then(Value::as_str) == Some("queued");
    let blocked = run.get("lastSignal").and_then(Value::as_str) == Some("blocked:workspace_trust");
    (queued && blocked).then(|| {
        let dir = run
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("它的工作目录");
        format!("Captain 在等你确认信任 {dir}（侧边栏 🙋 等你）。")
    })
}

/// Who holds an agent's terminal, as far as this pane knows.
///
/// The daemon passes keys to an agent's pty only while the run is taken over (TECH_DESIGN §6.2), a
/// taken-over run is never reaped as idle, and Captain's messages to it wait. So the pane takes the
/// run over when the person comes in (focus, or the first key) and hands it back when they leave
/// (focus moves away, the client detaches, the pane closes): the v2 form of enter / `^b o`.
///
/// The daemon also hands a run back by itself once the dialog it was taken over for is answered,
/// and then drops keys (#205): after any run event, the next key checks before it is sent.
#[derive(Debug, Default)]
pub struct Holder {
    /// The run this pane took over.
    pub taken: Option<String>,
    /// A run event came since the last check: the daemon may have handed the run back.
    stale: bool,
}

/// What the holder wants done about the run on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    Take,
    Release,
    /// Ask the daemon whether the run is still taken over.
    Check,
    Nothing,
}

impl Holder {
    pub fn heard(&mut self, run: &str, h: Heard) -> Hold {
        match h {
            Heard::FocusOut if self.taken.is_some() => Hold::Release,
            Heard::FocusIn | Heard::Typed if self.taken.as_deref() != Some(run) => Hold::Take,
            Heard::Typed if self.stale => Hold::Check,
            Heard::FocusOut | Heard::FocusIn | Heard::Typed => Hold::Nothing,
        }
    }

    pub fn run_changed(&mut self) {
        self.stale = true;
    }

    pub fn took(&mut self, run: &str) {
        self.taken = Some(run.to_owned());
        self.stale = false;
    }

    pub fn checked(&mut self, still_ours: bool) {
        self.stale = false;
        if !still_ours {
            self.taken = None;
        }
    }

    pub fn released(&mut self) {
        self.taken = None;
        self.stale = false;
    }
}

/// Carries out what the holder wants about `run` after the person did `h`.
fn hold(env: &Env, holder: &mut Holder, run: &str, h: Heard) {
    match holder.heard(run, h) {
        Hold::Take => {
            if let Some(old) = holder.taken.clone().filter(|o| o != run) {
                let _ = takeover(env, &old, false);
            }
            if takeover(env, run, true).is_ok() {
                holder.took(run);
            }
        }
        Hold::Release => {
            if let Some(old) = holder.taken.clone() {
                let _ = takeover(env, &old, false);
            }
            holder.released();
        }
        Hold::Check => {
            let ours = taken_over(env, run).unwrap_or(true);
            holder.checked(ours);
            if !ours && takeover(env, run, true).is_ok() {
                holder.took(run);
            }
        }
        Hold::Nothing => {}
    }
}

/// Sets `flag` on every run event, on a connection of its own, for as long as the pane lives.
fn watch_runs(env: &Env, flag: &Arc<AtomicBool>) {
    let (env, flag) = (env.clone(), Arc::clone(flag));
    let _ = std::thread::Builder::new()
        .name("runs".into())
        .spawn(move || {
            loop {
                if let Ok(opts) = ClientOptions::from_env(&env)
                    && let Ok(conn) = Connection::connect(&opts)
                    && let Ok(sub) = conn.subscribe(&["run".to_owned()], None)
                {
                    // A dropped connection may have hidden a hand-back: check on the next key.
                    flag.store(true, Ordering::SeqCst);
                    while sub.events.recv().is_ok() {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
}

/// A pane bound to a place: when the run ends or is replaced, it attaches to the next one.
pub fn follow(env: &Env, place: &Place) -> Result<i32, CaptainError> {
    let opts = ClientOptions::from_env(env)?;
    let mut tty = Tty::open()?;
    let agent = matches!(place, Place::Agent(_));
    if let Place::Agent(root) = place {
        let (env, root, tx) = (env.clone(), root.clone(), tty.sender());
        let _ = std::thread::Builder::new()
            .name("pointer".into())
            .spawn(move || {
                let mut last = pointed(&env, &root);
                loop {
                    std::thread::sleep(POINTER_POLL);
                    let now = pointed(&env, &root);
                    if now != last {
                        last = now;
                        if tx.send(crate::local::attach::Input::Retarget).is_err() {
                            return;
                        }
                    }
                }
            });
    }
    let mut holder = Holder::default();
    let run_events = Arc::new(AtomicBool::new(false));
    if agent {
        watch_runs(env, &run_events);
    }
    // What the person is typing to a task with no agent, kept while the pane looks again.
    let mut line = String::new();
    let result = loop {
        let waiting = match current_run(env, place) {
            Ok(Ok(run)) if agent && connect(env).is_ok_and(|c| stream::is_stream(&c, &run)) => {
                // A headless run has no terminal to relay: follow its stream as text.
                match stream::follow(env, &tty, &run) {
                    None => break Ok(0),
                    Some(_) => continue,
                }
            }
            Ok(Ok(run)) => {
                let mut keys = |h: Heard| {
                    if !agent {
                        return;
                    }
                    if run_events.swap(false, Ordering::SeqCst) {
                        holder.run_changed();
                    }
                    hold(env, &mut holder, &run, h);
                };
                match tty.relay(&opts, &run, None, agent, &mut keys) {
                    Ok(End::Eof) => break Ok(0),
                    Ok(End::Ended { state, .. }) => {
                        // An ended run is nobody's to hold: say so rather than leave it marked.
                        if holder.taken.as_deref() == Some(run.as_str()) {
                            let _ = takeover(env, &run, false);
                            holder.released();
                        }
                        format!("会话结束（{state}），等下一个…")
                    }
                    Ok(End::Error(m)) => format!("终端断了：{m}，重连中…"),
                    Ok(End::Detached | End::Retarget) => String::new(),
                    // The run ended between the lookup and the attach: its socket is gone. Look
                    // again at once rather than show a connection error for a run that is over.
                    Err(_) if !connect(env).and_then(|c| alive(&c, &run)).unwrap_or(true) => {
                        String::new()
                    }
                    Err(e) => format!("连不上终端：{}，重试中…", e.body.message),
                }
            }
            Ok(Err(why)) => {
                if let (Place::Agent(root), true) = (place, why == NO_AGENT) {
                    let shown = ended(env, &tty, place, root, &why, &mut line);
                    match shown {
                        None => break Ok(0),
                        Some(_) => continue,
                    }
                }
                why
            }
            Err(e) => unreachable_text(&e),
        };
        if waiting.is_empty() {
            // Pointed elsewhere: attach to the new place at once.
            continue;
        }
        Tty::message(&waiting);
        if !tty.idle(Duration::from_secs(2)) {
            break Ok(0);
        }
    };
    if let Some(run) = holder.taken {
        let _ = takeover(env, &run, false);
    }
    result
}

/// Only a failed connection is "can't reach captaind"; anything else the daemon refused says what
/// to do (#348: an untrusted workspace read as a dead daemon, and its hint was dropped).
fn unreachable_text(e: &CaptainError) -> String {
    if e.body.code == ErrorCode::DaemonUnavailable {
        return format!("连不上 captaind：{}，重试中…", e.body.message);
    }
    match &e.body.hint {
        Some(h) => format!("{}（{h}），重试中…", e.body.message),
        None => format!("{}，重试中…", e.body.message),
    }
}

fn takeover(env: &Env, run: &str, on: bool) -> Result<Value, CaptainError> {
    connect(env)?.call(
        "run.takeover",
        &json!({"id": run, "on": on}),
        &CallOptions::default(),
    )
}

fn taken_over(env: &Env, run: &str) -> Result<bool, CaptainError> {
    let r = connect(env)?.call("run.get", &json!({"id": run}), &CallOptions::default())?;
    Ok(r.get("run")
        .and_then(|r| r.get("takenOver"))
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_dead_daemon_reads_as_unreachable() {
        let down = CaptainError::new(ErrorCode::DaemonUnavailable, "no socket");
        assert_eq!(
            unreachable_text(&down),
            "连不上 captaind：no socket，重试中…"
        );
        let untrusted =
            CaptainError::new(ErrorCode::Conflict, "Claude has not been trusted in /ws")
                .with_hint("open `claude` there once and trust the folder");
        assert_eq!(
            unreachable_text(&untrusted),
            "Claude has not been trusted in /ws（open `claude` there once and trust the folder），重试中…"
        );
    }

    #[test]
    fn comes_in_takes_leaves_hands_back() {
        let mut h = Holder::default();
        assert_eq!(h.heard("r_1", Heard::FocusIn), Hold::Take);
        h.took("r_1");
        assert_eq!(h.heard("r_1", Heard::Typed), Hold::Nothing);
        // A run event: the next key checks the daemon still gives it the keys (#205).
        h.run_changed();
        assert_eq!(h.heard("r_1", Heard::Typed), Hold::Check);
        h.checked(false);
        assert_eq!(h.heard("r_1", Heard::Typed), Hold::Take);
        h.took("r_1");
        assert_eq!(h.heard("r_1", Heard::FocusOut), Hold::Release);
        h.released();
        assert_eq!(h.heard("r_1", Heard::FocusOut), Hold::Nothing);
        // A new run (rerun, resume) is taken again on the first key.
        h.took("r_1");
        assert_eq!(h.heard("r_2", Heard::Typed), Hold::Take);
    }

    #[test]
    fn captain_held_on_trust_says_so() {
        let run = json!({"state": "queued", "lastSignal": "blocked:workspace_trust", "cwd": "/w"});
        assert_eq!(
            trust_wait(&run).as_deref(),
            Some("Captain 在等你确认信任 /w（侧边栏 🙋 等你）。")
        );
        assert_eq!(trust_wait(&json!({"state": "queued"})), None);
        assert_eq!(
            trust_wait(&json!({"state": "running", "lastSignal": "blocked:workspace_trust"})),
            None
        );
    }
}
