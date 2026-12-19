//! The wiki window's loop: load, keys, and handing the terminal to `$EDITOR` for `e`.

use std::time::{Duration, Instant};

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::CaptainError;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use serde_json::{Value, json};

use super::{Act, Item, Wiki};
use crate::app::connect;
use crate::panel::sidebar::error_lines;
use crate::panel::{Term, enter, io_err};

fn list(conn: &Connection, query: &str) -> Result<Vec<Item>, CaptainError> {
    let none = CallOptions::default();
    let items = |v: &Value| {
        v.get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if query.trim().is_empty() {
        let v = conn.call("wiki.list", &json!({}), &none)?;
        return Ok(items(&v).iter().map(|p| Item::of(p, None)).collect());
    }
    let v = conn.call("wiki.search", &json!({ "query": query }), &none)?;
    Ok(items(&v)
        .iter()
        .map(|h| {
            let snippet = h.get("snippet").and_then(Value::as_str).map(str::to_owned);
            Item::of(h.get("page").unwrap_or(&Value::Null), snippet)
        })
        .collect())
}

/// The editor gets the real terminal; the panel takes it back afterwards.
fn edit(env: &Env, conn: &Connection, term: &mut Term, id: &str) -> Result<String, String> {
    let _ = disable_raw_mode();
    let _ = execute!(std::io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
    let done = crate::wiki::edit_in_editor(env, conn, id);
    let _ = enable_raw_mode();
    let _ = execute!(std::io::stdout(), EnterAlternateScreen, EnableMouseCapture);
    let _ = term.clear();
    match done {
        Ok(Some(r)) => {
            let v = r
                .pointer("/page/version")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            Ok(format!("已保存，第 {v} 版"))
        }
        Ok(None) => Ok("没有改动".to_owned()),
        Err(e) => Err(error_lines("保存", &e).join(" ")),
    }
}

pub fn run(env: &Env) -> Result<i32, CaptainError> {
    let conn = connect(env)?;
    let (_guard, mut term) = enter()?;
    let mut ui = Wiki::default();
    ui.set(list(&conn, "")?);
    let mut loaded = Instant::now();
    loop {
        term.draw(|f| ui.draw(f)).map_err(|e| io_err(&e))?;
        if !event::poll(Duration::from_millis(250)).map_err(|e| io_err(&e))? {
            // Agents write pages while this is open: keep the list current (not while reading).
            if ui.page.is_none() && loaded.elapsed() > Duration::from_secs(3) {
                if let Ok(items) = list(&conn, &ui.query) {
                    ui.set(items);
                }
                loaded = Instant::now();
            }
            continue;
        }
        let Event::Key(k) = event::read().map_err(|e| io_err(&e))? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let none = CallOptions::default();
        let shown = |id: &str| conn.call("wiki.show", &json!({ "id": id }), &none);
        let result: Result<Option<String>, String> = match ui.key(&k) {
            Act::None => continue,
            Act::Quit => return Ok(0),
            Act::Open(id) => shown(&id)
                .map(|v| {
                    ui.open(v);
                    None
                })
                .map_err(|e| error_lines("打开", &e).join(" ")),
            Act::Search(_) | Act::List => list(&conn, &ui.query)
                .map(|items| {
                    ui.set(items);
                    None
                })
                .map_err(|e| error_lines("搜索", &e).join(" ")),
            Act::Edit(id) => {
                let r = edit(env, &conn, &mut term, &id).map(Some);
                if ui.page.is_some()
                    && let Ok(v) = shown(&id)
                {
                    ui.open(v);
                }
                if let Ok(items) = list(&conn, &ui.query) {
                    ui.set(items);
                }
                r
            }
        };
        ui.notice = match result {
            Ok(Some(m)) => Some((m, false)),
            Ok(None) => None,
            Err(m) => Some((m, true)),
        };
        loaded = Instant::now();
    }
}
