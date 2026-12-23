//! Key presses to the bytes a terminal program expects: legacy xterm sequences, or the kitty keyboard
//! protocol (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>) once the program pushed its flags.
//! Kitty is what makes Shift+Enter reach Claude Code as its own key (`CSI 13;2u`) with no setup.
//!
//! Platform-free on purpose: the GPUI view maps its keystroke to a `KeyPress`, and tests here pin
//! the bytes without a window.

use std::fmt::Write as _;

/// Kitty progressive-enhancement flags, numbered as the protocol does.
pub const KITTY_DISAMBIGUATE: u8 = 1;
pub const KITTY_EVENT_TYPES: u8 = 2;
pub const KITTY_ALTERNATE_KEYS: u8 = 4;
pub const KITTY_ALL_AS_ESCAPES: u8 = 8;
pub const KITTY_ASSOCIATED_TEXT: u8 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A key that types a character; holds the unshifted key (`a`, `1`, `/`), as kitty names keys.
    Char(char),
    Space,
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1–F12.
    F(u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // One flag per modifier key, as the protocol has them.
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// ⌘: app shortcuts (copy, paste, close) never reach the program.
    pub cmd: bool,
}

impl Mods {
    /// The protocol's modifier parameter: 1 + bits; 1 means none.
    fn param(self) -> u32 {
        1 + u32::from(self.shift) + 2 * u32::from(self.alt) + 4 * u32::from(self.ctrl)
    }

    fn any_but_shift(self) -> bool {
        self.alt || self.ctrl
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    /// What the key types with its modifiers (`A` for Shift+a); `None` for keys that type nothing.
    pub text: Option<String>,
    /// Auto-repeat (held key); reported as such only under kitty's event-types flag.
    pub repeat: bool,
}

/// The program's keyboard modes, read from the screen at each key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    pub kitty: u8,
    /// DECCKM: arrows and Home/End as `SS3 x` instead of `CSI x`.
    pub app_cursor: bool,
    /// A command line has the keys, not a full-screen program: [`edits_line`] applies.
    pub line: bool,
}

/// The bytes for `press`, or `None` when the key belongs to the app (⌘ shortcuts) or types nothing.
#[must_use]
pub fn encode(press: &KeyPress, modes: Modes) -> Option<Vec<u8>> {
    if press.mods.cmd {
        return edits_line(press).filter(|_| modes.line).map(|b| vec![b]);
    }
    if modes.kitty == 0 {
        legacy(press, modes)
    } else {
        kitty(press, modes)
    }
}

/// ⌘←, ⌘→ and ⌘⌫ as the Mac's text fields have them, in the control bytes shells and Claude Code
/// edit their line with: start, end, clear (Ghostty and VS Code send the same). A full-screen
/// program would take them for something else: vim's Ctrl+A changes the number under the cursor.
fn edits_line(press: &KeyPress) -> Option<u8> {
    let only_cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    match press.key {
        _ if press.mods != only_cmd => None,
        Key::Left => Some(0x01),
        Key::Right => Some(0x05),
        Key::Backspace => Some(0x15),
        _ => None,
    }
}

/// Text typed through the input method or pasted: sent as it is, bracketed when the program asked.
#[must_use]
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    if !bracketed {
        return text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
    }
    // A pasted end marker would end the paste early and run the rest as keys.
    let clean = text.replace("\x1b[201~", "");
    let mut out = b"\x1b[200~".to_vec();
    out.extend_from_slice(clean.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

/// Cursor keys and the like share one shape in both protocols: `CSI 1;mods X` / `CSI n;mods ~`.
enum Shape {
    /// Final byte: arrows, Home/End, F1–F4.
    Letter(u8),
    /// `CSI n ~`: Insert, Delete, PageUp/Down, F5–F12.
    Tilde(u32),
}

fn shape(key: Key) -> Option<Shape> {
    Some(match key {
        Key::Up => Shape::Letter(b'A'),
        Key::Down => Shape::Letter(b'B'),
        Key::Right => Shape::Letter(b'C'),
        Key::Left => Shape::Letter(b'D'),
        Key::Home => Shape::Letter(b'H'),
        Key::End => Shape::Letter(b'F'),
        Key::F(n @ 1..=4) => Shape::Letter(b'P' + n - 1),
        Key::Insert => Shape::Tilde(2),
        Key::Delete => Shape::Tilde(3),
        Key::PageUp => Shape::Tilde(5),
        Key::PageDown => Shape::Tilde(6),
        Key::F(n @ 5..=12) => Shape::Tilde(match n {
            5 => 15,
            6..=10 => u32::from(n) + 11,
            _ => u32::from(n) + 12,
        }),
        _ => return None,
    })
}

fn shaped(s: &Shape, mods: Mods, app_cursor: bool, event: &str) -> Vec<u8> {
    let m = mods.param();
    match s {
        Shape::Letter(c) if m == 1 && event.is_empty() => {
            // SS3 for F1–F4 always, for cursor keys only in application cursor mode.
            if app_cursor || (b'P'..=b'S').contains(c) {
                vec![0x1b, b'O', *c]
            } else {
                vec![0x1b, b'[', *c]
            }
        }
        Shape::Letter(c) => {
            let mut v = format!("\x1b[1;{m}{event}").into_bytes();
            v.push(*c);
            v
        }
        Shape::Tilde(n) if m == 1 && event.is_empty() => format!("\x1b[{n}~").into_bytes(),
        Shape::Tilde(n) => format!("\x1b[{n};{m}{event}~").into_bytes(),
    }
}

fn legacy(press: &KeyPress, modes: Modes) -> Option<Vec<u8>> {
    let m = press.mods;
    let esc_if_alt = |mut v: Vec<u8>| {
        if m.alt {
            v.insert(0, 0x1b);
        }
        v
    };
    // The word keys of Terminal.app and VS Code. The Mac's own zsh knows no other: `CSI 1;3D`
    // typed `;3D` into the command (12/23).
    let only_alt = m.alt && !m.shift && !m.ctrl;
    match press.key {
        Key::Left if only_alt => return Some(b"\x1bb".to_vec()),
        Key::Right if only_alt => return Some(b"\x1bf".to_vec()),
        _ => {}
    }
    if let Some(s) = shape(press.key) {
        return Some(shaped(&s, m, modes.app_cursor, ""));
    }
    Some(match press.key {
        // No legacy code tells Shift+Enter from Enter; Claude Code reads ESC CR (Alt+Enter) as a
        // new line, which is what `/terminal-setup` makes other terminals send.
        Key::Enter if m.shift || m.alt => b"\x1b\r".to_vec(),
        Key::Enter => b"\r".to_vec(),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => esc_if_alt(b"\t".to_vec()),
        Key::Backspace if m.ctrl => esc_if_alt(vec![0x08]),
        Key::Backspace => esc_if_alt(vec![0x7f]),
        Key::Escape => esc_if_alt(vec![0x1b]),
        Key::Space if m.ctrl => esc_if_alt(vec![0]),
        Key::Space => esc_if_alt(b" ".to_vec()),
        Key::Char(c) if m.ctrl => esc_if_alt(vec![ctrl_byte(c)?]),
        Key::Char(c) => {
            let text = press.text.clone().unwrap_or_else(|| c.to_string());
            esc_if_alt(text.into_bytes())
        }
        _ => return None,
    })
}

/// Ctrl+key in the legacy encoding (C0 controls), for the keys that have one.
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => (c as u8) & 0x1f,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '/' | '7' => 0x1f,
        '8' => 0x7f,
        _ => return None,
    })
}

/// The kitty key code for keys that are not cursor-shaped.
fn kitty_code(key: Key) -> Option<u32> {
    Some(match key {
        Key::Char(c) => u32::from(c.to_lowercase().next().unwrap_or(c)),
        Key::Space => 32,
        Key::Enter => 13,
        Key::Tab => 9,
        Key::Backspace => 127,
        Key::Escape => 27,
        _ => return None,
    })
}

fn kitty(press: &KeyPress, modes: Modes) -> Option<Vec<u8>> {
    let flags = modes.kitty;
    let m = press.mods;
    let event = if press.repeat && flags & KITTY_EVENT_TYPES != 0 {
        ":2"
    } else {
        ""
    };
    if let Some(s) = shape(press.key) {
        // Kitty keeps the legacy forms for these, with modifiers and event type in the parameters;
        // DECCKM no longer applies once a program speaks kitty.
        return Some(shaped(&s, m, false, event));
    }
    let code = kitty_code(press.key)?;
    let all = flags & KITTY_ALL_AS_ESCAPES != 0;
    let types_text = matches!(press.key, Key::Char(_) | Key::Space);
    if !all && event.is_empty() {
        // Under "disambiguate" only, plain keys keep their legacy bytes: text, and Enter/Tab/
        // Backspace with no modifier (the protocol's stated exception) or with Shift on text keys.
        let plain = !m.any_but_shift() && (types_text || !m.shift);
        if plain && press.key != Key::Escape {
            return legacy(press, Modes::default());
        }
    }
    let mut out = format!("\x1b[{code}");
    if flags & KITTY_ALTERNATE_KEYS != 0
        && m.shift
        && let Some(shifted) = press.text.as_deref().and_then(single_char)
        && u32::from(shifted) != code
    {
        let _ = write!(out, ":{}", u32::from(shifted));
    }
    let text: Option<String> = (flags & KITTY_ASSOCIATED_TEXT != 0 && all && !m.any_but_shift())
        .then(|| press.text.clone())
        .flatten()
        .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
    let mp = m.param();
    if let Some(t) = text {
        let cps: Vec<String> = t.chars().map(|c| u32::from(c).to_string()).collect();
        let _ = write!(out, ";{mp}{event};{}", cps.join(":"));
    } else if mp != 1 || !event.is_empty() {
        let _ = write!(out, ";{mp}{event}");
    }
    out.push('u');
    Some(out.into_bytes())
}

fn single_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
