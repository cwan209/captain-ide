//! The host: the terminal loop, and calls to the daemon and the mux.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use serde_json::Value;

use super::super::model::Data;
use super::super::sidebar::{Notice, call_options, error_lines};
use super::super::store::Store;
use super::{DOUBLE_CLICK, Mouse, NOTICE_FOR, Out, Page};

struct TermGuard;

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

fn io_err(e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("terminal: {e}"))
}

/// A call in flight: its label, who wants the answer, the notice shown when it was made, the reply.
type Waiting = (
    Option<String>,
    Option<(usize, String)>,
    Option<Notice>,
    Receiver<Result<Value, CaptainError>>,
);

/// Sorts raw mouse events, telling a double click from two clicks.
#[derive(Debug, Default)]
struct Clicks {
    last: Option<(u16, u16, Instant)>,
}

impl Clicks {
    fn sort(&mut self, m: MouseEvent) -> Option<Mouse> {
        Some(match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let now = Instant::now();
                let double = self.last.is_some_and(|(x, y, at)| {
                    x == m.column && y == m.row && now.duration_since(at) < DOUBLE_CLICK
                });
                self.last = if double {
                    None
                } else {
                    Some((m.column, m.row, now))
                };
                if double { Mouse::Double } else { Mouse::Click }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                // Anything between two clicks makes them two clicks: a click, a right-click menu
                // and one more click was a double click, racing the mux's own click-to-focus.
                self.last = None;
                Mouse::Right
            }
            MouseEventKind::ScrollDown => Mouse::WheelDown,
            MouseEventKind::ScrollUp => Mouse::WheelUp,
            _ => return None,
        })
    }
}

pub fn run(env: Env, root: String, select: Option<String>) -> Result<i32, CaptainError> {
    let mux = env.get("CAPTAIN_MUX_SOCKET").map(PathBuf::from);
    // Comments, plans and verdicts are published as `task` events: the store's own topics carry
    // them, and Data::bumps counts every event for views that fetch their own data.
    let sel_env = env.clone();
    let editor = super::editor::command(env.get("VISUAL"), env.get("EDITOR"));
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
    let mut page = Page::new(root);
    page.select(select);
    let mut data = Data::default();
    let mut host = Host {
        store,
        mux,
        waiting: Vec::new(),
        editor,
        redraw: false,
    };
    let mut clicks = Clicks::default();
    // The agent pane next to the page shows the selected node's terminal (T3).
    let mut pointed = String::new();
    let mut dirty = true;
    let mut shown: Option<Notice> = None;
    let mut shown_at = Instant::now();
    loop {
        let mut outs = Vec::new();
        let mut fresh = false;
        while let Ok(d) = host.store.updates.try_recv() {
            data = d;
            fresh = true;
        }
        if fresh {
            // Deleted or archived elsewhere: the window closes rather than say "找不到任务".
            let gone = data.loaded
                && data.connected
                && data
                    .node(&page.root)
                    .is_none_or(|n| n.archived_at.is_some());
            if let (true, Some(sock)) = (gone, &host.mux) {
                crate::local::tui::close_task_window(sock, &page.root);
                return Ok(0);
            }
            outs.extend(page.changed(&data));
            dirty = true;
        }
        dirty |= host.poll(&mut page, &data, &mut outs);
        if page.notice != shown {
            shown.clone_from(&page.notice);
            shown_at = Instant::now();
        } else if page.notice.as_ref().is_some_and(|n| !n.error) && shown_at.elapsed() >= NOTICE_FOR
        {
            page.notice = None;
            shown = None;
            dirty = true;
        }
        for o in outs {
            if host.exec(o, &mut page, &data) {
                return Ok(0);
            }
        }
        let now = page.pointer(&data);
        if now != pointed {
            pointed = now;
            super::super::follow::point_at(&sel_env, &page.root, &pointed);
        }
        let repaint = std::mem::take(&mut host.redraw);
        if repaint || dirty {
            draw(&mut term, &mut page, &data, repaint)?;
            dirty = false;
        }
        // Everything already typed is handled before the next draw: under load a draw can take
        // longer than a double click, which is timed as the page reads the clicks.
        let mut wait = Duration::from_millis(50);
        while event::poll(wait).map_err(|e| io_err(&e))? {
            wait = Duration::ZERO;
            let new = match event::read().map_err(|e| io_err(&e))? {
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    clicks.last = None;
                    page.key(&k, &data)
                }
                Event::Mouse(m) => clicks
                    .sort(m)
                    .map(|kind| page.mouse(kind, m.column, m.row, &data))
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            dirty = true;
            for o in new {
                if host.exec(o, &mut page, &data) {
                    return Ok(0);
                }
            }
        }
    }
}

/// Draws the page; after an editor had the terminal, a blank frame first, so the next one
/// writes every cell it left behind (`Terminal::clear` asks the terminal for the cursor, which can
/// time out).
fn draw(
    term: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    page: &mut Page,
    data: &Data,
    repaint: bool,
) -> Result<(), CaptainError> {
    if repaint {
        term.draw(|f| f.render_widget(ratatui::widgets::Clear, f.area()))
            .map_err(|e| io_err(&e))?;
    }
    term.draw(|f| page.draw(f, data)).map_err(|e| io_err(&e))?;
    Ok(())
}

/// Carries out what the page asks: calls to the daemon, windows and focus through the mux.
#[derive(Debug)]
struct Host {
    store: Store,
    mux: Option<PathBuf>,
    waiting: Vec<Waiting>,
    editor: Vec<String>,
    /// The terminal was lent to an editor: draw every cell again.
    redraw: bool,
}

impl Host {
    /// Hands finished calls to the page. True when any finished.
    fn poll(&mut self, page: &mut Page, d: &Data, outs: &mut Vec<Out>) -> bool {
        let mut done = Vec::new();
        self.waiting
            .retain(|(label, reply, before, rx)| match rx.try_recv() {
                Ok(r) => {
                    done.push((label.clone(), reply.clone(), before.clone(), r));
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            });
        let any = !done.is_empty();
        for (label, reply, before, r) in done {
            match (&label, &r) {
                // The view that asked for the answer says what happened.
                _ if reply.is_some() => {}
                // A late "好了" must not wipe an error or a question ("再按 enter 取消…") that came
                // up after the call was made; the one the call answered (its own confirmation)
                // gives way.
                (Some(_), Ok(_))
                    if page.notice.as_ref().is_some_and(|n| n.error) && page.notice != before => {}
                (Some(l), Ok(_)) => {
                    page.notice = Some(Notice {
                        lines: vec![format!("{l}：好了")],
                        error: false,
                    });
                }
                (Some(l), Err(e)) => {
                    page.notice = Some(Notice {
                        lines: error_lines(l, e),
                        error: true,
                    });
                }
                (None, Err(e)) => {
                    page.notice = Some(Notice {
                        lines: error_lines("读取", e),
                        error: true,
                    });
                }
                (None, Ok(_)) => {}
            }
            if let Some((view, tag)) = reply {
                outs.extend(page.reply(view, &tag, r, d));
            }
        }
        any
    }

    /// True when the panel should exit.
    fn exec(&mut self, o: Out, page: &mut Page, d: &Data) -> bool {
        let failed = match o {
            Out::Quit => return true,
            Out::Call {
                label,
                method,
                params,
                confirmed,
                dry_run,
                reply,
            } => match self.store.call(
                method,
                &params,
                &CallOptions {
                    dry_run,
                    ..call_options(confirmed)
                },
            ) {
                Ok(rx) => {
                    self.waiting.push((label, reply, page.notice.clone(), rx));
                    None
                }
                // A fetch has no label; its method name means nothing to the person (#264).
                Err(e) => Some(error_lines(label.as_deref().unwrap_or("读取"), &e)),
            },
            Out::OpenElsewhere { root, select } => match &self.mux {
                Some(sock) => {
                    let title = d.node(&root).map_or(root.as_str(), |n| n.title.as_str());
                    crate::local::tui::open_task_window(sock, &root, title, select.as_deref())
                        .err()
                        .map(|e| vec![format!("打不开任务窗口：{e}")])
                }
                None => Some(vec![
                    "单独运行时没有别的窗口可开（在 capi tui 里才行）。".into(),
                ]),
            },
            Out::Home => match &self.mux {
                Some(sock) => crate::local::tui::focus_home(sock)
                    .err()
                    .map(|e| vec![format!("回不到主页：{e}")]),
                None => Some(vec!["单独运行时没有主页（在 capi tui 里才行）。".into()]),
            },
            Out::Edit { reply, text } => {
                let r = super::editor::edit(&self.editor, &text)
                    .map(Value::String)
                    .map_err(|e| CaptainError::new(ErrorCode::Usage, e));
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = tx.send(r);
                self.waiting
                    .push((None, Some(reply), page.notice.clone(), rx));
                self.redraw = true;
                None
            }
            Out::FocusAgent => match &self.mux {
                Some(sock) => crate::local::tui::focus_agent(sock, &page.root)
                    .err()
                    .map(|e| vec![format!("切不到 agent 终端：{e}")]),
                None => Some(vec![
                    "单独运行时没有 agent 终端（在 capi tui 里才行）。".into(),
                ]),
            },
        };
        if let Some(lines) = failed {
            page.notice = Some(Notice { lines, error: true });
        }
        false
    }
}
