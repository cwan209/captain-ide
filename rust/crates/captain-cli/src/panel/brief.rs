//! Panels that do one thing and close: a bound key (`^b B`) runs them in a window of their own,
//! which the mux closes when they exit. They say what happened, then put the person back in the
//! window the key was pressed in (`CAPTAIN_MUX_FROM`).

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use captain_client::Env;
use captain_mux::control::{Request, WindowTarget, request};
use captain_protocol::CaptainError;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

use super::io_err;
use super::sidebar::error_lines;
use crate::app::connect;
use crate::local::open::{launch, login_url};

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

    #[test]
    fn a_task_window_opens_its_task_page() {
        assert_eq!(web_hash(Some("task:t_1a2b")), "#/task/t_1a2b");
        assert_eq!(web_hash(Some("0")), "#/");
        assert_eq!(web_hash(Some("archived")), "#/");
        assert_eq!(web_hash(None), "#/");
    }
}
