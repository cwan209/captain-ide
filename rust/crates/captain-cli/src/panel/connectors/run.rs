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

/// The sign-in page in the default browser, on a Mac (or in `CAPTAIN_BROWSER`, which tests set);
/// elsewhere the address on screen is the way.
fn open_browser(url: &str) -> bool {
    let Some(program) = crate::local::open::browser(&Env::from_process()) else {
        return false;
    };
    // No shell: the URL is one argument. Quiet, so nothing scribbles over the page.
    Command::new(program)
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
            Act::SetTools(name, tools) => {
                set(&conn, &name, json!({"autoApprove": tools})).map(|()| {
                    if tools.is_empty() {
                        format!("{name}：不允许任何工具")
                    } else {
                        format!("{name}：允许 {}", tools.join(", "))
                    }
                })
            }
            Act::SetRoles(name, roles) => set(&conn, &name, json!({"roles": roles}))
                .map(|()| format!("{name}：给 {}", roles.join(", "))),
            Act::Add { name, url } => conn
                .call(
                    "connector.add",
                    &json!({"name": name, "url": url}),
                    &CallOptions::default(),
                )
                .map(|_| {
                    // So the notice's `l` signs in to the one just added.
                    page.focus = Some(name.clone());
                    format!("已添加 {name}，按 l 登录")
                })
                .map_err(|e| error_lines("添加", &e).join(" ")),
            Act::Remove(name) => {
                // The page's second D is the confirmation the daemon asks for.
                let opts = CallOptions {
                    confirmed: true,
                    ..CallOptions::default()
                };
                conn.call("connector.remove", &json!({"name": name}), &opts)
                    .map(|_| format!("已移除 {name}"))
                    .map_err(|e| error_lines("移除", &e).join(" "))
            }
        };
        page.notice = Some(match done {
            Ok(m) => (m, false),
            Err(m) => (m, true),
        });
        page.set(load(&conn)?);
        loaded = Instant::now();
    }
}

fn set(conn: &Connection, name: &str, mut change: Value) -> Result<(), String> {
    change["name"] = json!(name);
    conn.call("connector.set", &change, &CallOptions::default())
        .map(|_| ())
        .map_err(|e| error_lines("保存", &e).join(" "))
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
