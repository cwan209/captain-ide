//! Panes bound to a place, not a run (V2-RUST §4.3): `capi panel captain` and
//! `capi panel agent <task>` show whichever run works there now, and move on by themselves when it
//! ends or is replaced (rotation, resume, rerun).
//!
//! In a main task's window the agent pane shows the node selected on the task page, not only the
//! root: the page names it with [`point_at`] and the pane switches within a moment (TS TUI showed
//! the selected node's terminal; a subtask's permission dialog is answered there).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Env};
use captain_protocol::CaptainError;
use serde_json::{Value, json};

use crate::app::connect;
use crate::local::attach::{End, Heard, Tty};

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
            let t = conn.call("task.get", &json!({"id": task}), &none)?;
            let t = t.get("task").cloned().unwrap_or(Value::Null);
            let title = t.get("title").and_then(Value::as_str).unwrap_or(&task);
            if let Some(run) = t.get("currentRunId").and_then(Value::as_str) {
                return Ok(Ok(run.to_owned()));
            }
            // A parent's leader works while its children do; it has the terminal then.
            if let Some(leader) = t.get("leaderRunId").and_then(Value::as_str) {
                let r = conn.call("run.get", &json!({"id": leader}), &none)?;
                let ended = r
                    .get("run")
                    .and_then(|r| r.get("endedAt"))
                    .is_some_and(|e| !e.is_null());
                if !ended {
                    return Ok(Ok(leader.to_owned()));
                }
            }
            Ok(Err(format!("「{title}」现在没有 agent 在跑。")))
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

/// How often typing re-checks that the run is still ours: the daemon hands a run back by itself
/// once the dialog it was taken over for is answered, and then drops keys (#205).
const RECHECK: Duration = Duration::from_secs(1);

/// Who holds an agent's terminal, as far as this pane knows.
///
/// The daemon passes keys to an agent's pty only while the run is taken over (TECH_DESIGN §6.2), a
/// taken-over run is never reaped as idle, and Captain's messages to it wait. So the pane takes the
/// run over when the person comes in (focus, or the first key) and hands it back when they leave
/// (focus moves away, the client detaches, the pane closes): the v2 form of enter / `^b o`.
#[derive(Debug, Default)]
pub struct Holder {
    /// The run this pane took over.
    pub taken: Option<String>,
    checked: Option<Instant>,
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
    pub fn heard(&mut self, run: &str, h: Heard, now: Instant) -> Hold {
        match h {
            Heard::FocusOut if self.taken.is_some() => Hold::Release,
            Heard::FocusIn | Heard::Typed if self.taken.as_deref() != Some(run) => Hold::Take,
            Heard::FocusOut | Heard::FocusIn => Hold::Nothing,
            Heard::Typed => {
                if self
                    .checked
                    .is_some_and(|t| now.duration_since(t) < RECHECK)
                {
                    Hold::Nothing
                } else {
                    Hold::Check
                }
            }
        }
    }

    pub fn took(&mut self, run: &str, now: Instant) {
        self.taken = Some(run.to_owned());
        self.checked = Some(now);
    }

    pub fn checked(&mut self, still_ours: bool, now: Instant) {
        self.checked = Some(now);
        if !still_ours {
            self.taken = None;
        }
    }

    pub fn released(&mut self) {
        self.taken = None;
        self.checked = None;
    }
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
    let result = loop {
        let waiting = match current_run(env, place) {
            Ok(Ok(run)) => {
                let mut keys = |h: Heard| {
                    if !agent {
                        return;
                    }
                    let now = Instant::now();
                    match holder.heard(&run, h, now) {
                        Hold::Take => {
                            if let Some(old) = holder.taken.clone().filter(|o| o != &run) {
                                let _ = takeover(env, &old, false);
                            }
                            if takeover(env, &run, true).is_ok() {
                                holder.took(&run, now);
                            }
                        }
                        Hold::Release => {
                            if let Some(old) = holder.taken.clone() {
                                let _ = takeover(env, &old, false);
                            }
                            holder.released();
                        }
                        Hold::Check => {
                            let ours = taken_over(env, &run).unwrap_or(true);
                            holder.checked(ours, now);
                            if !ours && takeover(env, &run, true).is_ok() {
                                holder.took(&run, now);
                            }
                        }
                        Hold::Nothing => {}
                    }
                };
                match tty.relay(&opts, &run, None, agent, &mut keys) {
                    Ok(End::Eof) => break Ok(0),
                    Ok(End::Ended { state, .. }) => format!("会话结束（{state}），等下一个…"),
                    Ok(End::Error(m)) => format!("终端断了：{m}，重连中…"),
                    Ok(End::Detached | End::Retarget) => String::new(),
                    Err(e) => format!("连不上终端：{}，重试中…", e.body.message),
                }
            }
            Ok(Err(why)) => why,
            Err(e) => format!("连不上 captaind：{}，重试中…", e.body.message),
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
    fn comes_in_takes_leaves_hands_back() {
        let t0 = Instant::now();
        let mut h = Holder::default();
        assert_eq!(h.heard("r_1", Heard::FocusIn, t0), Hold::Take);
        h.took("r_1", t0);
        assert_eq!(h.heard("r_1", Heard::Typed, t0), Hold::Nothing);
        // A second later typing checks the daemon still gives it the keys.
        let t1 = t0 + RECHECK;
        assert_eq!(h.heard("r_1", Heard::Typed, t1), Hold::Check);
        h.checked(false, t1);
        assert_eq!(h.heard("r_1", Heard::Typed, t1), Hold::Take);
        h.took("r_1", t1);
        assert_eq!(h.heard("r_1", Heard::FocusOut, t1), Hold::Release);
        h.released();
        assert_eq!(h.heard("r_1", Heard::FocusOut, t1), Hold::Nothing);
        // A new run (rerun, resume) is taken again on the first key.
        h.took("r_1", t1);
        assert_eq!(h.heard("r_2", Heard::Typed, t1), Hold::Take);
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
