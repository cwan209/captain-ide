//! `capi panel plan <root>`: the plan tab on its own, in a pane or a plain terminal. The task page
//! frame (T1) hosts the same [`PlanView`]; this runner gives it a one-line input, notices and the
//! calls, so the plan review works (and is tested) before and apart from the frame.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, Env};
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
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use serde_json::Value;

use super::plan::{PlanEffect, PlanView, PromptFor};
use super::plandata::PlanData;
use super::planstore::PlanStore;
use super::review;
use crate::panel::sidebar::error_lines;

const NOTICE_FOR: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flash {
    pub text: String,
    pub error: bool,
}

/// An input line the view asked for.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub label: String,
    pub purpose: PromptFor,
    pub text: String,
}

/// Calls in flight, each with the words for its outcome.
#[derive(Debug, Default)]
pub struct Calls {
    calls: Vec<InFlight>,
}

type Answer = Receiver<Result<Value, CaptainError>>;

/// label, notice on success, method, answer.
type InFlight = (String, String, &'static str, Answer);

impl Calls {
    pub fn push(&mut self, label: String, ok: String, method: &'static str, rx: Answer) {
        self.calls.push((label, ok, method, rx));
    }

    pub fn poll(&mut self) -> Vec<Flash> {
        let mut out = Vec::new();
        self.calls
            .retain(|(label, ok, method, rx)| match rx.try_recv() {
                Ok(Ok(_)) => {
                    out.push(Flash {
                        text: ok.clone(),
                        error: false,
                    });
                    false
                }
                Ok(Err(e)) => {
                    out.push(Flash {
                        text: refusal(label, method, &e),
                        error: true,
                    });
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            });
        out
    }
}

/// A refusal in the TUI's words: approve lists what each node lacks (§9 #10), a plan check says
/// why it did not start, anything else gives the daemon's message with its hint.
#[must_use]
pub fn refusal(label: &str, method: &str, e: &CaptainError) -> String {
    match (method, e.body.code) {
        ("plan.approve", _) => review::refusal(e),
        ("plan.check", ErrorCode::Conflict) => "这棵树已经在检查了，等它的意见出来再按 K".into(),
        ("plan.check", ErrorCode::Validation) => "这里没有可检查的拆分：先加子任务".into(),
        _ => error_lines(label, e).join(" · "),
    }
}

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

/// Feed a key to the input line. `Some(true)` submits, `Some(false)` cancels.
pub fn prompt_key(p: &mut Prompt, code: KeyCode) -> Option<bool> {
    match code {
        KeyCode::Enter => Some(true),
        KeyCode::Esc => Some(false),
        KeyCode::Backspace => {
            p.text.pop();
            None
        }
        KeyCode::Char(c) => {
            p.text.push(c);
            None
        }
        _ => None,
    }
}

/// The plan view with what a pane needs around it.
#[derive(Debug, Default)]
pub struct Host {
    pub view: PlanView,
    pub data: PlanData,
    calls: Calls,
    prompt: Option<Prompt>,
    flash: Option<(Flash, Instant)>,
}

impl Host {
    /// Take in what arrived; true when the screen changed.
    fn tick(&mut self, store: &PlanStore) -> bool {
        let mut dirty = false;
        while let Ok(d) = store.updates.try_recv() {
            self.data = d;
            dirty = true;
        }
        for f in self.calls.poll() {
            self.flash = Some((f, Instant::now()));
            dirty = true;
        }
        // Success notices fade; errors stay until a key, since they may need reading twice.
        if self
            .flash
            .as_ref()
            .is_some_and(|(f, at)| !f.error && at.elapsed() >= NOTICE_FOR)
        {
            self.flash = None;
            dirty = true;
        }
        dirty
    }

    pub fn draw(&mut self, f: &mut ratatui::Frame<'_>) {
        let a = f.area();
        let body = Rect {
            height: a.height.saturating_sub(1),
            ..a
        };
        self.view.draw(f, body, &self.data);
        let bottom = Rect {
            y: a.y + a.height.saturating_sub(1),
            height: 1,
            ..a
        };
        let line = if let Some(p) = &self.prompt {
            Line::from(vec![
                Span::raw(format!(" {}：{}", p.label, p.text)),
                Span::styled(
                    "  enter 发送 · esc 取消",
                    Style::default().fg(Color::DarkGray),
                ),
            ])
        } else if let Some((fl, _)) = &self.flash {
            let fg = if fl.error { Color::Red } else { Color::Green };
            Line::from(Span::styled(
                format!(" {}", fl.text),
                Style::default().fg(fg),
            ))
        } else {
            Line::from(Span::styled(
                self.view.hint(),
                Style::default().fg(Color::Yellow),
            ))
        };
        f.render_widget(Paragraph::new(line), bottom);
    }

    /// One terminal event. `true` to quit.
    pub fn event(&mut self, ev: &Event, store: &PlanStore) -> bool {
        let effect = match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    return true;
                }
                self.key(k.code)
            }
            Event::Mouse(m) => {
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        self.view.click(m.column, m.row);
                    }
                    MouseEventKind::ScrollDown => self.view.wheel(true),
                    MouseEventKind::ScrollUp => self.view.wheel(false),
                    _ => {}
                }
                PlanEffect::None
            }
            _ => PlanEffect::None,
        };
        self.apply(effect, store)
    }

    fn key(&mut self, code: KeyCode) -> PlanEffect {
        let Some(p) = self.prompt.as_mut() else {
            self.flash = self
                .flash
                .take()
                .filter(|(f, _)| f.error && code != KeyCode::Esc);
            return self.view.key(&self.data, code);
        };
        match prompt_key(p, code) {
            Some(true) => {
                let e = PlanView::submit(&p.purpose, &p.text);
                self.prompt = None;
                e
            }
            Some(false) => {
                self.prompt = None;
                PlanEffect::None
            }
            None => PlanEffect::None,
        }
    }

    fn apply(&mut self, effect: PlanEffect, store: &PlanStore) -> bool {
        match effect {
            PlanEffect::None | PlanEffect::Back => {}
            PlanEffect::Unhandled { key, .. } => return key == KeyCode::Char('q'),
            PlanEffect::Flash { text, error } => {
                self.flash = Some((Flash { text, error }, Instant::now()));
            }
            PlanEffect::Prompt { label, purpose } => {
                self.prompt = Some(Prompt {
                    label,
                    purpose,
                    text: String::new(),
                });
            }
            PlanEffect::Call {
                label,
                ok,
                method,
                params,
            } => match store.call(method, &params, &CallOptions::default()) {
                Ok(rx) => self.calls.push(label, ok, method, rx),
                Err(e) => {
                    let text = refusal(&label, method, &e);
                    self.flash = Some((Flash { text, error: true }, Instant::now()));
                }
            },
        }
        false
    }
}

pub fn run(env: Env, root: String) -> Result<i32, CaptainError> {
    let store = PlanStore::start(env, root);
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
    let mut host = Host::default();
    let mut dirty = true;
    loop {
        dirty |= host.tick(&store);
        if dirty {
            term.draw(|f| host.draw(f)).map_err(|e| io_err(&e))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50)).map_err(|e| io_err(&e))? {
            continue;
        }
        let ev = event::read().map_err(|e| io_err(&e))?;
        dirty = true;
        if host.event(&ev, &store) {
            return Ok(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_read_in_words() {
        let e = CaptainError::new(ErrorCode::Conflict, "already checking");
        assert_eq!(
            refusal("检查拆分", "plan.check", &e),
            "这棵树已经在检查了，等它的意见出来再按 K"
        );
        let e = CaptainError::new(ErrorCode::Validation, "no");
        assert_eq!(refusal("批准", "plan.approve", &e), "批准失败：no");
        let mut p = Prompt {
            label: String::new(),
            purpose: PromptFor::Reply("ct_1".into()),
            text: String::new(),
        };
        assert_eq!(prompt_key(&mut p, KeyCode::Char('好')), None);
        prompt_key(&mut p, KeyCode::Char('x'));
        prompt_key(&mut p, KeyCode::Backspace);
        assert_eq!(p.text, "好");
        assert_eq!(prompt_key(&mut p, KeyCode::Enter), Some(true));
    }
}
