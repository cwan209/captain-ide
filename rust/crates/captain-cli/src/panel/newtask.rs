//! `capi panel new` (`^b c`): a new main task in one step. It is made a draft, like Captain's
//! plans, so nothing runs until its plan is approved; then its window opens. A workspace of
//! several repositories asks which one here, not when the first agent fails to start (§15.2).
//! It also asks for the brief and acceptance criteria (#248): approving a leaf needs both, and
//! nothing else on the way told the person so. Either may be left empty when the task is to be
//! split (only leaves need them); the plan tab names what is missing at the first `y`.

use std::time::Duration;

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::CaptainError;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Position;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::sidebar::error_lines;
use super::{enter, io_err};
use crate::app::connect;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Title,
    /// Which repository, for this title; the names offered.
    Repo {
        title: String,
        repos: Vec<String>,
    },
    Brief {
        title: String,
        repo: Option<String>,
    },
    Acceptance {
        title: String,
        repo: Option<String>,
        brief: String,
    },
}

/// What the form made, for `task.create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub title: String,
    /// `None` = the workspace itself, `Some("-")` = no repository.
    pub repo: Option<String>,
    pub brief: String,
    pub acceptance: String,
}

#[derive(Debug)]
pub struct Form {
    pub step: Step,
    pub text: String,
    pub error: Option<String>,
}

/// What the form wants after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Stay,
    Quit,
    /// The title is in: ask the daemon whether a repository must be chosen.
    Titled(String),
    Create(NewTask),
}

impl Default for Form {
    fn default() -> Self {
        Self {
            step: Step::Title,
            text: String::new(),
            error: None,
        }
    }
}

impl Form {
    pub fn key(&mut self, k: &KeyEvent) -> Next {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('c') if ctrl => Next::Quit,
            KeyCode::Esc => Next::Quit,
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                Next::Stay
            }
            KeyCode::Backspace => {
                self.text.pop();
                Next::Stay
            }
            KeyCode::Char(c) if !ctrl => {
                self.text.push(c);
                Next::Stay
            }
            KeyCode::Enter => {
                let text = self.text.trim().to_owned();
                match self.step.clone() {
                    Step::Title | Step::Repo { .. } if text.is_empty() => Next::Stay,
                    Step::Title => Next::Titled(text),
                    Step::Repo { title, .. } => {
                        self.ask_brief(title, Some(text));
                        Next::Stay
                    }
                    Step::Brief { title, repo } => {
                        self.step = Step::Acceptance {
                            title,
                            repo,
                            brief: text,
                        };
                        self.text.clear();
                        Next::Stay
                    }
                    Step::Acceptance { title, repo, brief } => Next::Create(NewTask {
                        title,
                        repo,
                        brief,
                        acceptance: text,
                    }),
                }
            }
            _ => Next::Stay,
        }
    }

    /// The title (and repository) are in: the brief comes next.
    pub fn ask_brief(&mut self, title: String, repo: Option<String>) {
        self.step = Step::Brief { title, repo };
        self.text.clear();
    }

    pub fn draw(&self, f: &mut Frame<'_>) {
        let area = f.area();
        let label = match &self.step {
            Step::Title => "新主任务（草稿，批准前不会跑）".to_owned(),
            Step::Repo { title, repos } => {
                let names = if repos.is_empty() {
                    "工作区下没有仓库".to_owned()
                } else {
                    repos.join(" / ")
                };
                format!(
                    "「{title}」在哪个仓库（{names}；- = 不用仓库，文件放在 workspace 的 Artifacts/）"
                )
            }
            Step::Brief { title, .. } => {
                format!("「{title}」要做什么（brief；⏎ 留空 = 先不写，交给 Captain 拆）")
            }
            Step::Acceptance { title, .. } => {
                format!("「{title}」怎样算完成（验收标准；不拆的话批准前必须有）")
            }
        };
        let mut lines = vec![
            Line::styled(label, Style::default().add_modifier(Modifier::BOLD)),
            Line::from(vec![Span::raw("> "), Span::raw(self.text.clone())]),
            Line::raw(""),
        ];
        if let Some(e) = &self.error {
            lines.push(Line::styled(e.clone(), Style::default().fg(Color::Red)));
        }
        lines.push(Line::styled(
            "⏎ 确定  Esc 取消",
            Style::default().fg(Color::DarkGray),
        ));
        let block = Block::default().borders(Borders::ALL).title(" 新主任务 ");
        let inner = block.inner(area);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        let x = inner.x + 2 + u16::try_from(self.text.width()).unwrap_or(0);
        f.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y + 1,
        ));
    }
}

/// `None` when the workspace is itself a repository (no choice to make), else the names.
fn repo_choice(conn: &Connection) -> Result<Option<Vec<String>>, CaptainError> {
    let ws = conn.call("system.repos", &json!({}), &CallOptions::default())?;
    if ws
        .get("workspaceIsRepo")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        return Ok(None);
    }
    Ok(Some(
        ws.get("repos")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    ))
}

fn create(conn: &Connection, t: &NewTask) -> Result<String, CaptainError> {
    let mut params = json!({"title": t.title, "phase": "draft"});
    for (k, v) in [("brief", &t.brief), ("acceptance", &t.acceptance)] {
        if !v.is_empty() {
            params[k] = json!(v);
        }
    }
    match t.repo.as_deref() {
        Some("-") => params["noRepo"] = json!(true),
        Some(r) => params["repo"] = json!(r),
        None => {}
    }
    let r = conn.call("task.create", &params, &CallOptions::default())?;
    Ok(r.get("task")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

pub fn run(env: &Env) -> Result<i32, CaptainError> {
    let conn = connect(env)?;
    let mux = env.get("CAPTAIN_MUX_SOCKET").map(std::path::PathBuf::from);
    let (_guard, mut term) = enter()?;
    let mut form = Form::default();
    loop {
        term.draw(|f| form.draw(f)).map_err(|e| io_err(&e))?;
        if !event::poll(Duration::from_millis(500)).map_err(|e| io_err(&e))? {
            continue;
        }
        let Event::Key(k) = event::read().map_err(|e| io_err(&e))? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let task = match form.key(&k) {
            Next::Stay => continue,
            Next::Quit => return Ok(0),
            Next::Titled(title) => {
                match repo_choice(&conn) {
                    Ok(None) => form.ask_brief(title, None),
                    Ok(Some(repos)) => {
                        form.step = Step::Repo { title, repos };
                        form.text.clear();
                    }
                    Err(e) => form.error = Some(error_lines("查仓库", &e).join(" ")),
                }
                continue;
            }
            Next::Create(t) => t,
        };
        match create(&conn, &task) {
            Ok(id) => {
                if let Some(sock) = &mux {
                    // The draft's window takes over; this one closes as the program exits.
                    let _ = crate::local::tui::open_task_window(sock, &id, &task.title, None);
                }
                return Ok(0);
            }
            Err(e) => form.error = Some(error_lines("新建", &e).join(" ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::task::testing::{code, key, screen};

    fn typed(f: &mut Form, text: &str) -> Next {
        for c in text.chars() {
            f.key(&key(c));
        }
        f.key(&code(KeyCode::Enter))
    }

    #[test]
    fn title_repo_brief_acceptance() {
        let mut f = Form::default();
        for c in "Solo 任务".chars() {
            f.key(&key(c));
        }
        assert!(screen(50, 8, |fr| f.draw(fr)).contains("> Solo 任务"));
        assert_eq!(
            f.key(&code(KeyCode::Enter)),
            Next::Titled("Solo 任务".into())
        );
        f.step = Step::Repo {
            title: "Solo 任务".into(),
            repos: vec!["a".into(), "b".into()],
        };
        f.text.clear();
        assert!(screen(70, 8, |fr| f.draw(fr)).contains("a / b；- = 不用仓库"));
        assert_eq!(typed(&mut f, "-"), Next::Stay);
        assert!(screen(90, 8, |fr| f.draw(fr)).contains("「Solo 任务」要做什么（brief"));
        assert_eq!(typed(&mut f, "写脚本"), Next::Stay);
        assert!(screen(90, 8, |fr| f.draw(fr)).contains("怎样算完成（验收标准"));
        assert_eq!(
            typed(&mut f, "能跑"),
            Next::Create(NewTask {
                title: "Solo 任务".into(),
                repo: Some("-".into()),
                brief: "写脚本".into(),
                acceptance: "能跑".into(),
            })
        );
        assert_eq!(f.key(&code(KeyCode::Esc)), Next::Quit);
    }

    #[test]
    fn brief_and_acceptance_may_be_left_empty() {
        let mut f = Form::default();
        f.ask_brief("拆给 Captain".into(), None);
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
        assert_eq!(
            f.key(&code(KeyCode::Enter)),
            Next::Create(NewTask {
                title: "拆给 Captain".into(),
                repo: None,
                brief: String::new(),
                acceptance: String::new(),
            })
        );
    }

    #[test]
    fn empty_title_is_not_sent() {
        let mut f = Form::default();
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
    }
}
