//! `capi panel connectors` (`^b k`): the MCP connectors the daemon signs in to for the agents,
//! what the web Connectors page and `capi connector` do (#260). `l` starts a sign-in: the page
//! opens in the browser on this Mac, and the address shows here for a browser elsewhere, whose
//! return address is pasted back with `p`. `t` edits the tools agents may call (any other is
//! refused by the daemon's proxy), `1`–`4` toggle which roles get the connector, `a` adds one and
//! `D` twice removes one with its sign-in. Tokens never reach this program: `connector.list`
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
    /// The tools of this connector agents may call, comma or space separated.
    Tools(String),
    AddName,
    /// The https address for a connector of this name.
    AddUrl(String),
}

/// The roles `1`–`4` toggle, in the order the daemon lists them.
pub const ROLES: [&str; 4] = ["captain", "leader", "worker", "verifier"];

/// What a key asks the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    None,
    Quit,
    Login(String),
    Complete(String),
    SetTools(String, Vec<String>),
    SetRoles(String, Vec<String>),
    Add { name: String, url: String },
    Remove(String),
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
    /// The connector to select once the list has it (one just added).
    pub focus: Option<String>,
    /// Armed for removal by a first `D`.
    pub armed: Option<String>,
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
        if let Some(i) = self
            .focus
            .as_ref()
            .and_then(|f| self.items.iter().position(|c| c.name == *f))
        {
            self.sel = i;
            self.focus = None;
        }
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
        let cur = self.selected().cloned();
        if k.code != KeyCode::Char('D') {
            self.armed = None;
        }
        let name = cur.as_ref().map(|c| c.name.clone());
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
            KeyCode::Char('l') | KeyCode::Enter => name.map_or(Act::None, Act::Login),
            KeyCode::Char('p') => self.ask(Purpose::Paste, String::new()),
            KeyCode::Char('a') => self.ask(Purpose::AddName, String::new()),
            KeyCode::Char('t') => match cur {
                Some(c) => self.ask(Purpose::Tools(c.name), c.auto_approve.join(", ")),
                None => Act::None,
            },
            KeyCode::Char(d @ '1'..='4') => {
                let (Some(c), Some(i)) = (cur, d.to_digit(10)) else {
                    return Act::None;
                };
                let role = ROLES[(i as usize).saturating_sub(1).min(ROLES.len() - 1)];
                let roles = ROLES
                    .iter()
                    .filter(|r| (**r == role) != c.roles.iter().any(|x| x == *r))
                    .map(|r| (*r).to_owned())
                    .collect();
                Act::SetRoles(c.name, roles)
            }
            KeyCode::Char('D') => match (name, self.armed.take()) {
                (Some(n), Some(armed)) if armed == n => Act::Remove(n),
                (Some(n), _) => {
                    self.armed = Some(n);
                    Act::None
                }
                (None, _) => Act::None,
            },
            _ => Act::None,
        }
    }

    fn ask(&mut self, purpose: Purpose, text: String) -> Act {
        self.notice = None;
        self.input = Some((purpose, text));
        Act::None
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
                // An empty tool list is an answer: no tools at all.
                if text.is_empty() && !matches!(purpose, Purpose::Tools(_)) {
                    return Act::None;
                }
                let act = match purpose.clone() {
                    Purpose::Paste => Act::Complete(text),
                    Purpose::Tools(name) => Act::SetTools(name, tool_list(&text)),
                    Purpose::AddName => {
                        // The address comes next, for this name.
                        self.input = Some((Purpose::AddUrl(text), String::new()));
                        return Act::None;
                    }
                    Purpose::AddUrl(name) => Act::Add { name, url: text },
                };
                self.input = None;
                return act;
            }
            _ => {}
        }
        Act::None
    }
}

/// `a, b c` → `[a, b, c]`: the web page's separators, duplicates dropped.
#[must_use]
pub fn tool_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in text
        .split([',', ' ', '，'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if !out.iter().any(|x| x == t) {
            out.push(t.to_owned());
        }
    }
    out
}
