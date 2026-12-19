//! The connectors page's loop: reads the list, makes the calls a key asks for, opens the
//! sign-in page.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind};
use crossterm::execute;
use serde_json::{Value, json};

use super::{Act, Conn, Page};
use crate::app::connect;
use crate::panel::sidebar::error_lines;
use crate::panel::{enter, io_err};

/// How often the list is read again: a sign-in finishes in the browser, not here.
const RELOAD: Duration = Duration::from_secs(2);

fn load(conn: &Connection) -> Result<Vec<Conn>, CaptainError> {
    #[derive(serde::Deserialize)]
    struct List {
        items: Vec<Conn>,
    }
    let v = conn.call("connector.list", &json!({}), &CallOptions::default())?;
    captain_protocol::Api::get()?.check_result("connector.list", &v)?;
    let l: List = serde_json::from_value(v)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("connector.list: {e}")))?;
    Ok(l.items)
}

/// The sign-in page in the default browser, on a Mac; elsewhere the address on screen is the way.
fn open_browser(url: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    // No shell: the URL is one argument. Quiet, so nothing scribbles over the page.
    Command::new("open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Turns off bracketed paste when the page closes.
struct PasteGuard;

impl Drop for PasteGuard {
    fn drop(&mut self) {
        let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    }
}

pub fn run(env: &Env) -> Result<i32, CaptainError> {
    let conn = connect(env)?;
    let (_guard, mut term) = enter()?;
    execute!(std::io::stdout(), EnableBracketedPaste).map_err(|e| io_err(&e))?;
    let _paste = PasteGuard;
    let mut page = Page::default();
    page.set(load(&conn)?);
    let mut loaded = Instant::now();
    loop {
        term.draw(|f| page.draw(f)).map_err(|e| io_err(&e))?;
        if !event::poll(Duration::from_millis(250)).map_err(|e| io_err(&e))? {
            if loaded.elapsed() > RELOAD {
                page.set(load(&conn)?);
                loaded = Instant::now();
            }
            continue;
        }
        let act = match event::read().map_err(|e| io_err(&e))? {
            Event::Key(k) if k.kind != KeyEventKind::Release => page.key(&k),
            Event::Paste(text) => {
                page.paste(&text);
                Act::None
            }
            _ => Act::None,
        };
        let done = match act {
            Act::None => continue,
            Act::Quit => return Ok(0),
            Act::Login(name) => login(&conn, &mut page, name),
            Act::Complete(url) => conn
                .call(
                    "connector.complete",
                    &json!({"url": url}),
                    &CallOptions::default(),
                )
                .map(|r| {
                    page.login = None;
                    let name = r
                        .pointer("/connector/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    format!("{name} 已连接")
                })
                .map_err(|e| error_lines("完成登录", &e).join(" ")),
        };
        page.notice = Some(match done {
            Ok(m) => (m, false),
            Err(m) => (m, true),
        });
        page.set(load(&conn)?);
        loaded = Instant::now();
    }
}

fn login(conn: &Connection, page: &mut Page, name: String) -> Result<String, String> {
    let r = conn
        .call(
            "connector.login",
            &json!({"name": name}),
            &CallOptions::default(),
        )
        .map_err(|e| error_lines("登录", &e).join(" "))?;
    let url = r
        .get("authorizeUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let opened = open_browser(&url);
    page.login = Some((name, url));
    Ok(if opened {
        "已在浏览器里打开登录页，登录完这里会自动变成已连接".to_owned()
    } else {
        "把下面的地址在浏览器里打开并登录".to_owned()
    })
}
