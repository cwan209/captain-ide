//! `capi panel connectors` (`^b k`): the MCP connectors the daemon signs in to for the agents,
//! what the web Connectors page and `capi connector` do (#260). `l` starts a sign-in: the page
//! opens in the browser on this Mac, and the address shows here for a browser elsewhere, whose
//! return address is pasted back with `p`. Tokens never reach this program: `connector.list`
//! has none, and the daemon keeps them in its secrets folder.

mod draw;
mod run;
#[cfg(test)]
mod tests;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

pub use run::run;

/// One `connector.list` item, as the daemon shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conn {
    pub name: String,
    pub url: String,
    pub roles: Vec<String>,
    pub auto_approve: Vec<String>,
    pub state: String,
    pub expires_at: Option<String>,
    pub last_error: Option<String>,
}

/// What a line of typing is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// The address a browser on another device landed on after signing in.
    Paste,
}

/// What a key asks the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    None,
    Quit,
    Login(String),
    Complete(String),
}

#[derive(Debug, Default)]
pub struct Page {
    pub items: Vec<Conn>,
    sel: usize,
    /// A line being typed, and what for.
    pub input: Option<(Purpose, String)>,
    /// The sign-in that was started last: connector and the page to open.
    pub login: Option<(String, String)>,
    pub notice: Option<(String, bool)>,
}

impl Page {
    #[must_use]
    pub fn selected(&self) -> Option<&Conn> {
        self.items.get(self.sel)
    }

    pub fn set(&mut self, items: Vec<Conn>) {
        // A sign-in that finished in the browser: say so once and stop showing its address.
        if let Some((name, _)) = &self.login
            && items
                .iter()
                .any(|c| c.name == *name && c.state == "connected")
        {
            self.notice = Some((format!("{name} 已连接"), false));
            self.login = None;
        }
        self.items = items;
        self.sel = self.sel.min(self.items.len().saturating_sub(1));
    }

    /// Pasted text (bracketed paste) goes into the line being typed.
    pub fn paste(&mut self, text: &str) {
        if let Some((_, line)) = &mut self.input {
            line.extend(text.chars().filter(|c| !c.is_control()));
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> Act {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return Act::Quit;
        }
        if self.input.is_some() {
            return self.type_key(k, ctrl);
        }
        let cur = self.selected().map(|c| c.name.clone());
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => Act::Quit,
            KeyCode::Up | KeyCode::Char('k') => {
                self.sel = self.sel.saturating_sub(1);
                Act::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.sel = (self.sel + 1).min(self.items.len().saturating_sub(1));
                Act::None
            }
            KeyCode::Char('l') | KeyCode::Enter => cur.map_or(Act::None, Act::Login),
            KeyCode::Char('p') => {
                self.notice = None;
                self.input = Some((Purpose::Paste, String::new()));
                Act::None
            }
            _ => Act::None,
        }
    }

    fn type_key(&mut self, k: &KeyEvent, ctrl: bool) -> Act {
        let Some((purpose, line)) = &mut self.input else {
            return Act::None;
        };
        match k.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Char('u') if ctrl => line.clear(),
            KeyCode::Backspace => {
                line.pop();
            }
            KeyCode::Char(c) if !ctrl => line.push(c),
            KeyCode::Enter => {
                let text = line.trim().to_owned();
                if text.is_empty() {
                    return Act::None;
                }
                let act = match purpose {
                    Purpose::Paste => Act::Complete(text),
                };
                self.input = None;
                return act;
            }
            _ => {}
        }
        Act::None
    }
}
