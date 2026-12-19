//! Panels that do one thing and close: a bound key (`^b B`, `^b a`) runs them in a window of their own,
//! which the mux closes when they exit. They say what happened, then put the person back in the
//! window the key was pressed in (`CAPTAIN_MUX_FROM`).

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use captain_client::Env;
use captain_mux::control::{Request, Target, WindowTarget, request};
use captain_protocol::CaptainError;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

use super::io_err;
use super::model::Data;
use super::sidebar::error_lines;
use super::store::snapshot;
use crate::app::connect;
use crate::local::open::{launch, login_url};
use crate::local::tui::open_task_window;

/// How long a note that needs no reading stays.
const GLANCE: Duration = Duration::from_millis(800);
/// A printed link works for 60 s; after that there is nothing left to copy.
const LINK_FOR: Duration = Duration::from_secs(60);
const ERROR_FOR: Duration = Duration::from_secs(30);

/// `^b B`: the browser version at the page the person is on: a task window opens that task, any
/// other window the home page (TECH_DESIGN §9.5). The TUI's only way to the dashboard, the shared
/// browser panel, images and whole diffs.
pub fn web(env: &Env) -> Result<i32, CaptainError> {
    let url = connect(env)
        .and_then(|c| login_url(&c))
        .map(|u| format!("{u}{}", web_hash(env.get("CAPTAIN_MUX_FROM"))));
    let (lines, stay) = match url.and_then(|u| launch(env, &u).map(|opened| (u, opened))) {
        Ok((_, true)) => (
            vec!["已在浏览器打开（登录链接 60 秒内有效）".to_owned()],
            GLANCE,
        ),
        // No browser to hand it to (Linux, ssh): the link, to copy or click in the terminal.
        Ok((u, false)) => (
            vec![
                "在浏览器里打开这个链接（60 秒内有效，只能用一次）：".to_owned(),
                String::new(),
                u,
                String::new(),
                "任意键关闭".to_owned(),
            ],
            LINK_FOR,
        ),
        Err(e) => {
            let mut l = error_lines("打开网页版", &e);
            l.push("任意键关闭".to_owned());
            (l, ERROR_FOR)
        }
    };
    show(&lines, stay)?;
    back(env);
    Ok(0)
}

/// Where `^b a` goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Jump {
    Nothing,
    /// The ask's main task window, with the ask's node selected.
    Task {
        root: String,
        title: String,
        node: String,
    },
    /// An ask with no task (a broken source, a trial): it is answered in Captain's pane, at home.
    Captain,
}

/// The first open ask, in the sidebar's 🙋 order (tree by tree, then the loose ones).
#[must_use]
pub fn next_jump(d: &Data) -> Jump {
    let Some(ask) = d.asks().next() else {
        return Jump::Nothing;
    };
    let Some(node) = ask.task_id.as_deref() else {
        return Jump::Captain;
    };
    let root = d.root_of(node);
    Jump::Task {
        root: root.to_owned(),
        title: d.node(root).map_or(root, |n| n.title.as_str()).to_owned(),
        node: node.to_owned(),
    }
}

/// `^b a`: the next thing waiting on the person, from any window (TUI.md §4, V2-RUST §4): its
/// main task's window with the asking node selected, or Captain's pane for an ask with no task.
pub fn next_ask(env: &Env) -> Result<i32, CaptainError> {
    let socket = env.get("CAPTAIN_MUX_SOCKET").map(PathBuf::from);
    let jumped = connect(env)
        .and_then(|c| snapshot(&c))
        .map(|d| next_jump(&d));
    let failed = match (jumped, socket) {
        (Ok(Jump::Nothing), _) => {
            show(&["没有等你的事".to_owned()], GLANCE * 2)?;
            back(env);
            return Ok(0);
        }
        (Ok(_), None) => "不在 capi tui 里，没有窗口可去".to_owned(),
        (Ok(Jump::Task { root, title, node }), Some(s)) => {
            match open_task_window(&s, &root, &title, Some(&node)) {
                Ok(()) => return Ok(0),
                Err(e) => format!("打不开任务窗口：{e}"),
            }
        }
        (Ok(Jump::Captain), Some(s)) => {
            let captain = Request::Focus {
                target: Target::Tag("captain".to_owned()),
            };
            match request(&s, &captain) {
                Ok(Ok(_)) => return Ok(0),
                Ok(Err(e)) => e.message,
                Err(e) => e.to_string(),
            }
        }
        (Err(e), _) => error_lines("找等你的事", &e).join("\n"),
    };
    let mut lines: Vec<String> = failed.lines().map(str::to_owned).collect();
    lines.push("任意键关闭".to_owned());
    show(&lines, ERROR_FOR)?;
    back(env);
    Ok(0)
}

/// The web route for the window a key was pressed in (packages/ui/src/routes.ts). The fragment
/// survives the login redirect, so the browser lands there.
#[must_use]
pub fn web_hash(from: Option<&str>) -> String {
    match from.and_then(|f| f.strip_prefix("task:")) {
        Some(task) => format!("#/task/{task}"),
        None => "#/".to_owned(),
    }
}

/// Prints `lines` as plain text, so a long link wraps and copies whole, then waits for a key or
/// `stay`, whichever comes first.
fn show(lines: &[String], stay: Duration) -> Result<(), CaptainError> {
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "\x1b[2J\x1b[H");
    for l in lines {
        let _ = write!(out, "{l}\r\n");
    }
    let _ = out.flush();
    drop(out);
    enable_raw_mode().map_err(|e| io_err(&e))?;
    let until = Instant::now() + stay;
    let waited = (|| {
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if event::poll(left).map_err(|e| io_err(&e))?
                && matches!(event::read().map_err(|e| io_err(&e))?, Event::Key(k) if k.kind != KeyEventKind::Release)
            {
                break;
            }
        }
        Ok(())
    })();
    let _ = disable_raw_mode();
    waited
}

/// Shows the window the key was pressed in again, before this one closes: the mux would otherwise
/// show its neighbour.
fn back(env: &Env) {
    let (Some(socket), Some(from)) = (env.get("CAPTAIN_MUX_SOCKET"), env.get("CAPTAIN_MUX_FROM"))
    else {
        return;
    };
    let target = from
        .parse::<usize>()
        .map_or_else(|_| WindowTarget::Tag(from.to_owned()), WindowTarget::Index);
    // Best effort: the window may have closed meanwhile.
    let _ = request(&PathBuf::from(socket), &Request::SelectWindow { target });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::model::{Ask, AskTree, Node};

    fn node(id: &str, parent: Option<&str>, title: &str) -> Node {
        Node {
            id: id.into(),
            parent_id: parent.map(Into::into),
            title: title.into(),
            ..Node::default()
        }
    }

    fn ask(id: &str, task: Option<&str>) -> Ask {
        Ask {
            id: id.into(),
            task_id: task.map(Into::into),
            ..Ask::default()
        }
    }

    #[test]
    fn the_first_ask_opens_its_main_task_on_the_asking_node() {
        let mut d = Data {
            nodes: vec![
                node("t_1", None, "上线个人博客"),
                node("t_2", Some("t_1"), "写文章"),
            ],
            ..Data::default()
        };
        assert_eq!(next_jump(&d), Jump::Nothing);
        d.loose_asks.push(ask("a_9", None));
        assert_eq!(
            next_jump(&d),
            Jump::Captain,
            "an ask with no task goes home"
        );
        d.ask_trees.push(AskTree {
            root_id: "t_1".into(),
            asks: vec![ask("a_1", Some("t_2"))],
            ..AskTree::default()
        });
        assert_eq!(
            next_jump(&d),
            Jump::Task {
                root: "t_1".into(),
                title: "上线个人博客".into(),
                node: "t_2".into(),
            },
            "trees come before loose asks, as in the sidebar"
        );
    }

    #[test]
    fn a_task_window_opens_its_task_page() {
        assert_eq!(web_hash(Some("task:t_1a2b")), "#/task/t_1a2b");
        assert_eq!(web_hash(Some("0")), "#/");
        assert_eq!(web_hash(Some("archived")), "#/");
        assert_eq!(web_hash(None), "#/");
    }
}
