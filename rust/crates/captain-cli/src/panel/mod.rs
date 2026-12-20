//! `capi panel …`: the programs that run in TUI panes (V2-RUST §4). Each is an ordinary terminal
//! program, like a shell in a pane: if one crashes, the daemon and the agents carry on.
//!
//! - `sidebar`: tasks, Needs you, actions (ratatui).
//! - `captain`: Captain's own terminal, following it across checkpoints and restarts.
//! - `agent <task>`: the terminal of whichever run is working on a task, following it as runs change.
//! - `task <root> [--select <node>]`: the task page (tree, detail, plan, code), left of the agent.
//! - `new`, `archived`, `connectors`, `wiki`: the windows `^b c`, `^b h`, `^b k` and `^b w` open.
//! - `web`: opens the browser version at the page the key was pressed on, then closes (`^b B`).
//! - `next-ask`: goes to the first thing waiting on the person, then closes (`^b a`).

pub mod archived;
pub mod brief;
pub mod buttons;
pub mod connectors;
pub mod edit;
pub mod follow;
pub mod loose;
pub mod model;
pub mod newtask;
pub mod sidebar;
pub mod store;
pub mod task;
pub mod wiki;
pub mod wrap;

use std::time::{Duration, Instant};

/// How long a success notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(5);

use captain_client::Env;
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

use crate::app::Ctx;
use crate::args::{GlobalOpts, usage};
use sidebar::{Effect, Key, Notice, Pending, Sidebar, call_options, error_lines};
use store::Store;

pub const USAGE: &str = "capi panel sidebar | captain | agent <task> | task <task> [--select <node>] | new | archived | connectors | web | next-ask | wiki   (run inside capi tui panes)";

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    match args.first().map(String::as_str) {
        Some("sidebar") => run_sidebar(ctx.env.clone()),
        Some("captain") => follow::follow(&ctx.env, &follow::Place::Captain),
        Some("agent") => {
            let task = args
                .get(1)
                .ok_or_else(|| usage("which task?").with_hint(USAGE))?;
            follow::follow(&ctx.env, &follow::Place::Agent(task.clone()))
        }
        Some("archived") => archived::run(&ctx.env),
        Some("connectors") => connectors::run(&ctx.env),
        Some("wiki") => wiki::run(&ctx.env),
        Some("new") => newtask::run(&ctx.env),
        Some("web") => brief::web(&ctx.env),
        Some("next-ask") => brief::next_ask(&ctx.env),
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
    let mut answering: Option<loose::Answer> = None;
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
            term.draw(|f| {
                ui.draw(f, &data);
                if let Some(a) = &answering {
                    a.draw(f, f.area());
                }
            })
            .map_err(|e| io_err(&e))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50)).map_err(|e| io_err(&e))? {
            continue;
        }
        let effect = match event::read().map_err(|e| io_err(&e))? {
            Event::Key(k) if k.kind != KeyEventKind::Release && answering.is_some() => {
                answer_key(&mut answering, &k)
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                key_of(k.code, k.modifiers).map_or(Effect::None, |key| ui.key(&data, &key))
            }
            Event::Mouse(m) => mouse(&mut ui, &data, m),
            _ => Effect::None,
        };
        dirty = true;
        match effect {
            Effect::None => {}
            Effect::Quit => return Ok(0),
            Effect::OpenTask(id) => open_task(mux.as_deref(), &data, &mut ui, &id, false),
            Effect::OpenAsk(id) => open_task(mux.as_deref(), &data, &mut ui, &id, true),
            Effect::NewTask => new_task(mux.as_deref(), &mut ui),
            Effect::Answer(id) => {
                answering = data.asks().find(|a| a.id == id).map(loose::Answer::new);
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

fn mouse(ui: &mut Sidebar, data: &model::Data, m: crossterm::event::MouseEvent) -> Effect {
    match m.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            ui.click_at(data, m.column, m.row, Instant::now())
        }
        MouseEventKind::Down(MouseButton::Right) => ui.right_click_at(data, m.row),
        MouseEventKind::ScrollDown => {
            ui.wheel(data, true);
            Effect::None
        }
        MouseEventKind::ScrollUp => {
            ui.wheel(data, false);
            Effect::None
        }
        _ => Effect::None,
    }
}

/// A key while the answer box is open: it takes every key; ⏎ sends through the sidebar's calls.
fn answer_key(answering: &mut Option<loose::Answer>, k: &crossterm::event::KeyEvent) -> Effect {
    let Some(a) = answering else {
        return Effect::None;
    };
    match a.key(k) {
        loose::Step::Stay => Effect::None,
        loose::Step::Cancel => {
            *answering = None;
            Effect::None
        }
        loose::Step::Send { ask, text } => {
            *answering = None;
            Effect::Call {
                label: "回答".into(),
                method: "ask.answer",
                params: serde_json::json!({"id": ask, "text": text}),
                confirmed: false,
            }
        }
        loose::Step::Decide { ask, allow } => {
            *answering = None;
            Effect::Call {
                label: if allow { "允许" } else { "拒绝" }.into(),
                method: "ask.decide",
                params: serde_json::json!({"id": ask, "decision": if allow { "allow" } else { "deny" }}),
                confirmed: false,
            }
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

/// `n` or 🆕: the new-main-task form in its own window, as `^b c` opens it.
fn new_task(mux: Option<&std::path::Path>, ui: &mut Sidebar) {
    let Some(socket) = mux else {
        ui.notice = Some(Notice {
            lines: vec!["单独运行时开不了窗口：用 capi panel new。".into()],
            error: false,
        });
        return;
    };
    if let Err(e) = crate::local::tui::open_new_task_window(socket) {
        ui.notice = Some(Notice {
            lines: vec![format!("打不开新任务窗口：{e}")],
            error: true,
        });
    }
}

/// ⏎ on a task: its main task's window, with a subtask selected there.
fn open_task(
    mux: Option<&std::path::Path>,
    data: &model::Data,
    ui: &mut Sidebar,
    id: &str,
    on_card: bool,
) {
    if let Some(socket) = mux {
        // A window per main task: a subtask opens its tree's window with it selected. An ask
        // always names its node, even the root: that restarts the page on its first tab, where
        // the card is, instead of the tab the window was left on.
        let root = data.root_of(id).to_owned();
        let select = (root != id || on_card).then_some(id);
        let title = data.node(&root).map_or(root.as_str(), |n| n.title.as_str());
        if let Err(e) = crate::local::tui::open_task_window(socket, &root, title, select) {
            ui.notice = Some(Notice {
                lines: vec![format!("打不开任务窗口：{e}")],
                error: true,
            });
        }
    } else {
        // Without the mux there is no window to open: the tree unfolds here instead.
        ui.toggle_tree(data, id);
        ui.notice = Some(Notice {
            lines: vec!["单独运行时 ⏎ 只展开树；在 capi tui 里会打开任务窗口。".into()],
            error: false,
        });
    }
}
