//! `capi panel new` (`^b c`): a new main task in one step, then its window opens. A workspace of
//! several repositories asks which one here, not when the first agent fails to start (§15.2).
//! The person picks how it starts (Luke 12/19: the choice was only Captain's sizing guess):
//! 先做计划 (the default) makes a draft, like Captain's plans, so nothing runs until its plan is
//! approved; 直接跑 makes the same draft and approves it at once, the `y y` of the plan tab, so
//! the scheduler starts its worker exactly as for any one-step plan.
//! It also asks for the brief and acceptance criteria (#248): approving a leaf needs both, and
//! nothing else on the way told the person so. For a plan either may be left empty when the task
//! is to be split (only leaves need them); the plan tab names what is missing at the first `y`.
//! 直接跑 approves now, so it needs both now.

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

use super::edit;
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
    /// 先做计划 or 直接跑; `run` is the one highlighted.
    Mode {
        title: String,
        repo: Option<String>,
        run: bool,
    },
    Brief {
        title: String,
        repo: Option<String>,
        run: bool,
    },
    Acceptance {
        title: String,
        repo: Option<String>,
        run: bool,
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
    /// 直接跑: approve it as soon as it exists.
    pub run: bool,
}

#[derive(Debug)]
pub struct Form {
    pub step: Step,
    pub text: String,
    /// Cursor, a byte offset into `text`.
    pub cur: usize,
    pub error: Option<String>,
    /// What already happened that Esc does not undo: a repository made with `+name` (#415).
    pub note: Option<String>,
}

/// What the form wants after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Stay,
    Quit,
    /// The title is in: ask the daemon whether a repository must be chosen.
    Titled(String),
    /// `+name` at the repository step (Luke 12/20): make that repository, then go on in it.
    NewRepo {
        title: String,
        name: String,
    },
    Create(NewTask),
}

impl Default for Form {
    fn default() -> Self {
        Self {
            step: Step::Title,
            text: String::new(),
            cur: 0,
            error: None,
            note: None,
        }
    }
}

impl Form {
    pub fn key(&mut self, k: &KeyEvent) -> Next {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if let Step::Mode { title, repo, run } = &mut self.step {
            match k.code {
                KeyCode::Char('c') if ctrl => return Next::Quit,
                KeyCode::Esc => return Next::Quit,
                KeyCode::Char('1') => *run = false,
                KeyCode::Char('2') => *run = true,
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => *run = !*run,
                KeyCode::Enter => {
                    self.step = Step::Brief {
                        title: std::mem::take(title),
                        repo: repo.take(),
                        run: *run,
                    };
                    self.text.clear();
                    self.cur = 0;
                }
                _ => {}
            }
            return Next::Stay;
        }
        match k.code {
            KeyCode::Char('c') if ctrl => Next::Quit,
            KeyCode::Esc => Next::Quit,
            KeyCode::Enter => {
                let text = self.text.trim().to_owned();
                match self.step.clone() {
                    Step::Title | Step::Repo { .. } if text.is_empty() => Next::Stay,
                    Step::Brief { run: true, .. } | Step::Acceptance { run: true, .. }
                        if text.is_empty() =>
                    {
                        self.error = Some("直接跑要马上批准，这一项不能空。".into());
                        Next::Stay
                    }
                    Step::Title => Next::Titled(text),
                    Step::Repo { title, .. } => match text.strip_prefix('+').map(str::trim) {
                        Some("") => Next::Stay,
                        Some(name) => Next::NewRepo {
                            title,
                            name: name.to_owned(),
                        },
                        None => {
                            self.ask_mode(title, Some(text));
                            Next::Stay
                        }
                    },
                    Step::Mode { .. } => Next::Stay,
                    Step::Brief { title, repo, run } => {
                        self.step = Step::Acceptance {
                            title,
                            repo,
                            run,
                            brief: text,
                        };
                        self.text.clear();
                        self.cur = 0;
                        self.error = None;
                        Next::Stay
                    }
                    Step::Acceptance {
                        title,
                        repo,
                        run,
                        brief,
                    } => Next::Create(NewTask {
                        title,
                        repo,
                        brief,
                        acceptance: text,
                        run,
                    }),
                }
            }
            _ => {
                edit::key(&mut self.text, &mut self.cur, k);
                Next::Stay
            }
        }
    }

    /// The title (and repository) are in: how it starts comes next, 先做计划 preselected.
    pub fn ask_mode(&mut self, title: String, repo: Option<String>) {
        self.step = Step::Mode {
            title,
            repo,
            run: false,
        };
        self.text.clear();
        self.cur = 0;
    }

    pub fn draw(&self, f: &mut Frame<'_>) {
        let area = f.area();
        let label = match &self.step {
            Step::Title => "新主任务".to_owned(),
            Step::Repo { title, repos } => {
                let names = if repos.is_empty() {
                    "工作区下没有仓库".to_owned()
                } else {
                    repos.join(" / ")
                };
                format!(
                    "「{title}」在哪个仓库（{names}；+名字 = 新建仓库；- = 不用仓库，文件放在 workspace 的 Artifacts/）"
                )
            }
            Step::Mode { title, .. } => format!("「{title}」怎么开始"),
            Step::Brief {
                title, run: false, ..
            } => format!("「{title}」要做什么（brief；⏎ 留空 = 先不写，交给 Captain 拆）"),
            Step::Brief {
                title, run: true, ..
            } => format!("「{title}」要做什么（brief；直接跑必须写）"),
            Step::Acceptance {
                title, run: false, ..
            } => format!("「{title}」怎样算完成（验收标准；不拆的话批准前必须有）"),
            Step::Acceptance {
                title, run: true, ..
            } => format!("「{title}」怎样算完成（验收标准；直接跑必须写）"),
        };
        let room = usize::from(area.width.saturating_sub(4 + 2));
        let (shown, at) = edit::view(&self.text, self.cur, room);
        let input = match &self.step {
            Step::Mode { run, .. } => mode_line(*run),
            _ => Line::from(vec![Span::raw("> "), Span::raw(shown)]),
        };
        let mut lines = vec![
            Line::styled(label, Style::default().add_modifier(Modifier::BOLD)),
            input,
            Line::raw(""),
        ];
        if let Some(n) = &self.note {
            lines.push(Line::styled(n.clone(), Style::default().fg(Color::Green)));
        }
        if let Some(e) = &self.error {
            lines.push(Line::styled(e.clone(), Style::default().fg(Color::Red)));
        }
        let keys = if matches!(self.step, Step::Mode { .. }) {
            "1 / 2 或 ←→ 选  ⏎ 确定  Esc 取消"
        } else {
            "⏎ 确定  ←→ 移动光标  ^u 清空  Esc 取消"
        };
        lines.push(Line::styled(keys, Style::default().fg(Color::DarkGray)));
        let block = Block::default().borders(Borders::ALL).title(" 新主任务 ");
        let inner = block.inner(area);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        if matches!(self.step, Step::Mode { .. }) {
            return;
        }
        let x = inner.x + 2 + u16::try_from(at).unwrap_or(0);
        f.set_cursor_position(Position::new(
            x.min(inner.right().saturating_sub(1)),
            inner.y + 1,
        ));
    }
}

/// The two choices, the picked one marked and reversed, each saying what it does.
fn mode_line(run: bool) -> Line<'static> {
    let choice = |on: bool, text: &'static str| {
        if on {
            Span::styled(
                format!("▸ {text}"),
                Style::default().add_modifier(Modifier::REVERSED),
            )
        } else {
            Span::raw(format!("  {text}"))
        }
    };
    Line::from(vec![
        choice(!run, "1 先做计划（草稿，批准前不会跑）"),
        Span::raw("   "),
        choice(run, "2 直接跑（马上批准，worker 开工）"),
    ])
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

/// Makes the task; for 直接跑 also approves it, the plan tab's `y y`. `Err` carries the id when
/// the draft was made but not approved, so its window still opens on it.
fn create(conn: &Connection, t: &NewTask) -> Result<String, (Option<String>, CaptainError)> {
    let id = create_draft(conn, t).map_err(|e| (None, e))?;
    if t.run {
        let v = conn
            .call("task.get", &json!({"id": id}), &CallOptions::default())
            .map_err(|e| (Some(id.clone()), e))?;
        let version = v.get("task").and_then(|t| t.get("version")).cloned();
        conn.call(
            "plan.approve",
            &json!({"id": id, "expectVersion": version}),
            &CallOptions::default(),
        )
        .map_err(|e| (Some(id.clone()), e))?;
    }
    Ok(id)
}

fn create_draft(conn: &Connection, t: &NewTask) -> Result<String, CaptainError> {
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
                    Ok(None) => form.ask_mode(title, None),
                    Ok(Some(repos)) => {
                        form.step = Step::Repo { title, repos };
                        form.text.clear();
                    }
                    Err(e) => form.error = Some(error_lines("查仓库", &e).join(" ")),
                }
                continue;
            }
            Next::NewRepo { title, name } => {
                match conn.call(
                    "repo.create",
                    &json!({"name": name}),
                    &CallOptions::default(),
                ) {
                    Ok(_) => {
                        form.error = None;
                        form.note =
                            Some(format!("已新建仓库 {name}（取消这个任务，仓库也会留着）"));
                        form.ask_mode(title, Some(name));
                    }
                    Err(e) => form.error = Some(new_repo_error(&name, &e)),
                }
                continue;
            }
            Next::Create(t) => t,
        };
        match create(&conn, &task) {
            Ok(id) => {
                if let Some(sock) = &mux {
                    // The task's window takes over; this one closes as the program exits.
                    let _ = crate::local::tui::open_task_window(sock, &id, &task.title, None);
                }
                return Ok(0);
            }
            Err((Some(id), e)) => {
                // The draft is there: say why it did not start, then open it on any key.
                form.error = Some(format!(
                    "{}（草稿已建好，按任意键打开它，在 plan 页批准）",
                    error_lines("批准", &e).join(" ")
                ));
                term.draw(|f| form.draw(f)).map_err(|e| io_err(&e))?;
                wait_key()?;
                if let Some(sock) = &mux {
                    let _ = crate::local::tui::open_task_window(sock, &id, &task.title, None);
                }
                return Ok(0);
            }
            Err((None, e)) => form.error = Some(error_lines("新建", &e).join(" ")),
        }
    }
}

/// A name that is taken says what to type instead, in the form's language (#414).
fn new_repo_error(name: &str, e: &CaptainError) -> String {
    if e.code() == captain_protocol::ErrorCode::Conflict {
        format!("已经有 {name} 了：是仓库的话直接填 {name}（不带 +），否则换个名字")
    } else {
        error_lines("新建仓库", e).join(" ")
    }
}

fn wait_key() -> Result<(), CaptainError> {
    loop {
        if let Event::Key(k) = event::read().map_err(|e| io_err(&e))?
            && k.kind != KeyEventKind::Release
        {
            return Ok(());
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
        assert!(screen(140, 8, |fr| f.draw(fr)).contains("a / b；+名字 = 新建仓库；- = 不用仓库"));
        assert_eq!(typed(&mut f, "-"), Next::Stay);
        let mode = screen(100, 8, |fr| f.draw(fr));
        assert!(mode.contains("「Solo 任务」怎么开始"), "{mode}");
        assert!(mode.contains("▸ 1 先做计划"), "plan is the default: {mode}");
        // Letters do nothing here: a stray key must not pick for the person.
        assert_eq!(typed(&mut f, "x"), Next::Stay);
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
                run: false,
            })
        );
        assert_eq!(f.key(&code(KeyCode::Esc)), Next::Quit);
    }

    #[test]
    fn run_now_needs_brief_and_acceptance() {
        let mut f = Form::default();
        f.ask_mode("马上跑".into(), None);
        f.key(&key('2'));
        assert!(screen(100, 8, |fr| f.draw(fr)).contains("▸ 2 直接跑"));
        f.key(&code(KeyCode::Left));
        assert!(screen(100, 8, |fr| f.draw(fr)).contains("▸ 1 先做计划"));
        f.key(&code(KeyCode::Tab));
        f.key(&code(KeyCode::Enter));
        assert!(screen(90, 8, |fr| f.draw(fr)).contains("要做什么（brief；直接跑必须写）"));
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
        assert!(screen(90, 8, |fr| f.draw(fr)).contains("直接跑要马上批准，这一项不能空"));
        assert_eq!(typed(&mut f, "改 README"), Next::Stay);
        assert!(!screen(90, 8, |fr| f.draw(fr)).contains("不能空"));
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
        assert_eq!(
            typed(&mut f, "README 有新段落"),
            Next::Create(NewTask {
                title: "马上跑".into(),
                repo: None,
                brief: "改 README".into(),
                acceptance: "README 有新段落".into(),
                run: true,
            })
        );
    }

    #[test]
    fn brief_and_acceptance_may_be_left_empty() {
        let mut f = Form::default();
        f.ask_mode("拆给 Captain".into(), None);
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
        assert_eq!(
            f.key(&code(KeyCode::Enter)),
            Next::Create(NewTask {
                title: "拆给 Captain".into(),
                repo: None,
                brief: String::new(),
                acceptance: String::new(),
                run: false,
            })
        );
    }

    #[test]
    fn plus_name_makes_a_new_repository() {
        let mut f = Form {
            step: Step::Repo {
                title: "记账".into(),
                repos: vec!["a".into()],
            },
            ..Form::default()
        };
        assert!(screen(120, 8, |fr| f.draw(fr)).contains("+名字 = 新建仓库"));
        assert_eq!(typed(&mut f, "+"), Next::Stay);
        f.text.clear();
        f.cur = 0;
        assert_eq!(
            typed(&mut f, "+budget"),
            Next::NewRepo {
                title: "记账".into(),
                name: "budget".into(),
            }
        );
    }

    #[test]
    fn empty_title_is_not_sent() {
        let mut f = Form::default();
        assert_eq!(f.key(&code(KeyCode::Enter)), Next::Stay);
    }
}
