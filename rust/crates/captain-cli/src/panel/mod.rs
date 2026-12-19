//! `capi panel …`: the programs that run in TUI panes (V2-RUST §4). Each is an ordinary terminal
//! program, like a shell in a pane: if one crashes, the daemon and the agents carry on.
//!
//! - `sidebar`: tasks, Needs you, actions (ratatui).
//! - `captain`: Captain's own terminal, following it across checkpoints and restarts.
//! - `agent <task>`: the terminal of whichever run is working on a task, following it as runs change.
//! - `task <root> [--select <node>]`: the task page (tree, detail, plan, code), left of the agent.

pub mod archived;
pub mod model;
pub mod newtask;
pub mod sidebar;
pub mod store;
pub mod task;

use std::time::{Duration, Instant};

/// How long a success notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(5);

use captain_client::{CallOptions, ClientOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use serde_json::{Value, json};

use crate::app::{Ctx, connect};
use crate::args::{GlobalOpts, usage};
use crate::local::attach::{End, Tty};
use sidebar::{Effect, Key, Notice, Pending, Sidebar, call_options, error_lines};
use store::Store;

pub const USAGE: &str = "capi panel sidebar | captain | agent <task> | task <task> [--select <node>] | new | archived   (run inside capi tui panes)";

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    match args.first().map(String::as_str) {
        Some("sidebar") => run_sidebar(ctx.env.clone()),
        Some("captain") => follow(&ctx.env, &Place::Captain),
        Some("agent") => {
            let task = args
                .get(1)
                .ok_or_else(|| usage("which task?").with_hint(USAGE))?;
            follow(&ctx.env, &Place::Agent(task.clone()))
        }
        Some("archived") => archived::run(&ctx.env),
        Some("new") => newtask::run(&ctx.env),
        Some("task") => match &args[1..] {
            [root] => task::run(ctx.env.clone(), root.clone(), None),
            [root, flag, node] if flag == "--select" => {
                task::run(ctx.env.clone(), root.clone(), Some(node.clone()))
            }
            _ => Err(usage("which task?").with_hint(USAGE)),
        },
        _ => Err(usage("which panel?").with_hint(USAGE)),
    }
}

/// Raw mode, alternate screen and mouse until dropped.
#[derive(Debug)]
pub struct TermGuard;

pub type Term = Terminal<CrosstermBackend<std::io::Stdout>>;

/// Takes the pane's terminal for a ratatui panel.
pub fn enter() -> Result<(TermGuard, Term), CaptainError> {
    enable_raw_mode().map_err(|e| io_err(&e))?;
    let guard = TermGuard;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        crossterm::cursor::Hide
    )
    .map_err(|e| io_err(&e))?;
    let term = Terminal::new(CrosstermBackend::new(std::io::stdout())).map_err(|e| io_err(&e))?;
    Ok((guard, term))
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            std::io::stdout(),
            DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}

#[must_use]
pub fn io_err(e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("terminal: {e}"))
}

fn key_of(code: KeyCode, mods: KeyModifiers) -> Option<Key> {
    Some(match code {
        KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => Key::Quit,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Char(c) => Key::Char(c),
        _ => return None,
    })
}

fn run_sidebar(env: Env) -> Result<i32, CaptainError> {
    let mux = env.get("CAPTAIN_MUX_SOCKET").map(std::path::PathBuf::from);
    let store = Store::start(env);
    enable_raw_mode().map_err(|e| io_err(&e))?;
    let _guard = TermGuard;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        crossterm::cursor::Hide
    )
    .map_err(|e| io_err(&e))?;
    let mut term =
        Terminal::new(CrosstermBackend::new(std::io::stdout())).map_err(|e| io_err(&e))?;
    let mut ui = Sidebar::default();
    let mut data = model::Data::default();
    let mut pending = Pending::default();
    let mut dirty = true;
    let mut shown: Option<Notice> = None;
    let mut shown_at = Instant::now();
    loop {
        while let Ok(d) = store.updates.try_recv() {
            data = d;
            dirty = true;
            ring(&ui.notifications(&data));
        }
        for n in pending.poll() {
            ui.notice = Some(n);
            dirty = true;
        }
        // Success notices fade; errors stay until Esc, since they may need reading twice.
        if ui.notice != shown {
            shown.clone_from(&ui.notice);
            shown_at = Instant::now();
        } else if ui.notice.as_ref().is_some_and(|n| !n.error) && shown_at.elapsed() >= NOTICE_FOR {
            ui.notice = None;
            shown = None;
            dirty = true;
        }
        if dirty {
            term.draw(|f| ui.draw(f, &data)).map_err(|e| io_err(&e))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50)).map_err(|e| io_err(&e))? {
            continue;
        }
        let effect = match event::read().map_err(|e| io_err(&e))? {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                key_of(k.code, k.modifiers).map_or(Effect::None, |key| ui.key(&data, &key))
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => ui.click(&data, m.row),
                MouseEventKind::ScrollDown => {
                    ui.wheel(&data, true);
                    Effect::None
                }
                MouseEventKind::ScrollUp => {
                    ui.wheel(&data, false);
                    Effect::None
                }
                _ => Effect::None,
            },
            _ => Effect::None,
        };
        dirty = true;
        match effect {
            Effect::None => {}
            Effect::Quit => return Ok(0),
            Effect::OpenTask(id) => {
                if let Some(socket) = &mux {
                    let title = data.node(&id).map_or(id.as_str(), |n| n.title.as_str());
                    if let Err(e) = crate::local::tui::open_task_window(socket, &id, title, None) {
                        ui.notice = Some(Notice {
                            lines: vec![format!("打不开任务窗口：{e}")],
                            error: true,
                        });
                    }
                } else {
                    // Without the mux there is no window to open: the tree unfolds here instead.
                    ui.toggle_tree(&id);
                    ui.notice = Some(Notice {
                        lines: vec!["单独运行时 ⏎ 只展开树；在 capi tui 里会打开任务窗口。".into()],
                        error: false,
                    });
                }
            }
            Effect::Call {
                label,
                method,
                params,
                confirmed,
            } => match store.call(method, &params, &call_options(confirmed)) {
                Ok(rx) => pending.push(label, rx),
                Err(e) => {
                    ui.notice = Some(Notice {
                        lines: error_lines(&label, &e),
                        error: true,
                    });
                }
            },
        }
    }
}

/// BEL, then an OSC 9 desktop notification per message; the mux passes both to the terminal.
fn ring(messages: &[String]) {
    use std::io::Write as _;
    if messages.is_empty() {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(b"\x07");
    for m in messages {
        // A notification body must not end the sequence early.
        let m: String = m.chars().filter(|c| !c.is_control()).collect();
        let _ = write!(out, "\x1b]9;{m}\x07");
    }
    let _ = out.flush();
}

#[derive(Debug, Clone)]
enum Place {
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
        Place::Agent(task) => {
            let t = conn.call("task.get", &json!({"id": task}), &none)?;
            let t = t.get("task").cloned().unwrap_or(Value::Null);
            let title = t.get("title").and_then(Value::as_str).unwrap_or(task);
            Ok(t.get("currentRunId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("「{title}」现在没有 agent 在跑。")))
        }
    }
}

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

/// A pane bound to a place, not a run (V2-RUST §4.3): when the run ends or is replaced (rotation,
/// resume, rerun), the pane attaches to the next one by itself.
///
/// The TS daemon passes keys to an agent's pty only while the run is taken over (TECH_DESIGN §6.2),
/// and a taken-over run is never reaped as idle. So an agent pane takes the run over at the first
/// key the person types, and hands it back when the pane closes.
fn follow(env: &Env, place: &Place) -> Result<i32, CaptainError> {
    let opts = ClientOptions::from_env(env)?;
    let mut tty = Tty::open()?;
    let mut taken: Option<String> = None;
    let result = loop {
        let waiting = match current_run(env, place) {
            Ok(Ok(run)) => {
                let mut take = || {
                    if matches!(place, Place::Agent(_))
                        && taken.as_deref() != Some(run.as_str())
                        && takeover(env, &run, true).is_ok()
                    {
                        taken = Some(run.clone());
                    }
                };
                match tty.relay(&opts, &run, None, &mut take) {
                    Ok(End::Eof) => break Ok(0),
                    Ok(End::Ended { state, .. }) => format!("会话结束（{state}），等下一个…"),
                    Ok(End::Error(m)) => format!("终端断了：{m}，重连中…"),
                    Ok(End::Detached) => String::new(),
                    Err(e) => format!("连不上终端：{}，重试中…", e.body.message),
                }
            }
            Ok(Err(why)) => why,
            Err(e) => format!("连不上 captaind：{}，重试中…", e.body.message),
        };
        Tty::message(&waiting);
        if !tty.idle(Duration::from_secs(2)) {
            break Ok(0);
        }
    };
    if let Some(run) = taken {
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

#[cfg(test)]
mod tests {
    use super::*;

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
