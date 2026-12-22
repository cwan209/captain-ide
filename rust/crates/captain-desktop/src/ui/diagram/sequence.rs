//! Reads Mermaid's sequence diagrams (`sequenceDiagram`): participants, messages with every arrow
//! kind, notes, and `alt`/`loop`/… blocks. Activation bars and colours are skipped. Anything else
//! is an error, so the block shows as code.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sequence {
    /// Names as shown, left to right.
    pub people: Vec<Vec<String>>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Message {
        from: usize,
        to: usize,
        text: Vec<String>,
        dotted: bool,
        head: bool,
    },
    Note {
        side: Side,
        from: usize,
        to: usize,
        text: Vec<String>,
    },
    /// `alt text`, `loop text`: a frame around what follows, up to its `Close`.
    Open(String),
    /// `else text`: a line across the innermost frame.
    Split(String),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Over,
    Left,
    Right,
}

/// More than this is not a picture anyone reads; it shows as code.
const MAX_PEOPLE: usize = 12;
const MAX_ITEMS: usize = 120;

const SKIPPED: [&str; 8] = [
    "activate ",
    "deactivate ",
    "destroy ",
    "title",
    "accTitle",
    "accDescr",
    "link ",
    "links ",
];

/// Arrows as `(token, dotted, has a head)`, longest first.
const ARROWS: [(&str, bool, bool); 10] = [
    ("<<-->>", true, true),
    ("<<->>", false, true),
    ("-->>", true, true),
    ("->>", false, true),
    ("--x", true, true),
    ("--)", true, true),
    ("-->", true, false),
    ("-x", false, true),
    ("-)", false, true),
    ("->", false, false),
];

/// Parses a fenced block's body. `Err` says, in English, what could not be read.
pub fn parse(src: &str) -> Result<Sequence, String> {
    let mut lines = src
        .lines()
        .map(|l| l.split("%%").next().unwrap_or("").trim())
        .map(|l| l.trim_end_matches(';').trim_end())
        .filter(|l| !l.is_empty());
    if lines.next() != Some("sequenceDiagram") {
        return Err("not a sequence diagram".into());
    }
    let mut p = Parser::default();
    for line in lines {
        p.statement(line)?;
    }
    if !p.open.is_empty() {
        return Err("a block without end".into());
    }
    if p.ids.is_empty() || p.ids.len() > MAX_PEOPLE || p.items.len() > MAX_ITEMS {
        return Err(format!(
            "{} participants, {} steps",
            p.ids.len(),
            p.items.len()
        ));
    }
    Ok(Sequence {
        people: p.names,
        items: p.items,
    })
}

#[derive(Default)]
struct Parser {
    ids: Vec<String>,
    names: Vec<Vec<String>>,
    items: Vec<Item>,
    /// Open blocks; false for one that draws no frame (`rect`, `box`).
    open: Vec<bool>,
    /// The next message's number, with `autonumber`.
    number: Option<usize>,
}

impl Parser {
    fn statement(&mut self, line: &str) -> Result<(), String> {
        if SKIPPED.iter().any(|k| line.starts_with(k)) {
            return Ok(());
        }
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match word {
            "autonumber" => self.number = Some(1),
            "create" => return self.statement(rest),
            "participant" | "actor" => {
                let (id, name) = rest.split_once(" as ").unwrap_or((rest, rest));
                let i = self.person(id)?;
                self.names[i] = text_lines(name);
            }
            "loop" | "alt" | "opt" | "par" | "critical" | "break" => {
                self.open.push(true);
                self.items.push(Item::Open(labelled(word, rest)));
            }
            "rect" | "box" => self.open.push(false),
            "else" | "and" | "option" if self.open.last() == Some(&true) => {
                self.items.push(Item::Split(labelled(word, rest)));
            }
            "end" => {
                if self.open.pop().ok_or("end without a block")? {
                    self.items.push(Item::Close);
                }
            }
            "Note" | "note" => self.note(rest)?,
            _ => self.message(line)?,
        }
        Ok(())
    }

    fn person(&mut self, id: &str) -> Result<usize, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("a participant without a name".into());
        }
        if let Some(i) = self.ids.iter().position(|x| x == id) {
            return Ok(i);
        }
        self.ids.push(id.to_owned());
        self.names.push(text_lines(id));
        Ok(self.ids.len() - 1)
    }

    fn note(&mut self, rest: &str) -> Result<(), String> {
        let (place, text) = rest.split_once(':').ok_or("a note without text")?;
        let (side, who) = [
            ("over ", Side::Over),
            ("left of ", Side::Left),
            ("right of ", Side::Right),
        ]
        .iter()
        .find_map(|(k, s)| Some((*s, place.strip_prefix(k)?)))
        .ok_or_else(|| format!("cannot place the note: {place}"))?;
        let (a, b) = who.split_once(',').unwrap_or((who, who));
        let (a, b) = (self.person(a)?, self.person(b)?);
        self.items.push(Item::Note {
            side,
            from: a.min(b),
            to: a.max(b),
            text: text_lines(text),
        });
        Ok(())
    }

    fn message(&mut self, line: &str) -> Result<(), String> {
        let (route, text) = line.split_once(':').unwrap_or((line, ""));
        let (at, (token, dotted, head)) = route
            .char_indices()
            .find_map(|(i, _)| {
                let arrow = ARROWS.iter().find(|(t, ..)| route[i..].starts_with(t))?;
                Some((i, *arrow))
            })
            .ok_or_else(|| format!("cannot read: {line}"))?;
        let to = route[at + token.len()..]
            .trim()
            .trim_start_matches(['+', '-']);
        let (from, to) = (self.person(&route[..at])?, self.person(to)?);
        let mut text = text_lines(text);
        if let Some(n) = &mut self.number {
            text[0] = format!("{n}. {}", text[0]);
            *n += 1;
        }
        self.items.push(Item::Message {
            from,
            to,
            text,
            dotted,
            head,
        });
        Ok(())
    }
}

fn labelled(word: &str, rest: &str) -> String {
    format!("{word} {rest}").trim_end().to_owned()
}

/// `<br>` breaks lines; always at least one.
fn text_lines(text: &str) -> Vec<String> {
    text.replace("<br />", "<br>")
        .replace("<br/>", "<br>")
        .split("<br>")
        .map(|l| l.trim().to_owned())
        .collect()
}

#[cfg(test)]
#[path = "sequence_tests.rs"]
mod tests;
