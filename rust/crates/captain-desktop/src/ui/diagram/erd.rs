//! Reads Mermaid's entity-relationship diagrams (`erDiagram`): tables with their fields, keys and
//! comments, and the relations between them in crow's-foot signs. Styling is skipped. Anything
//! else is an error, so the block shows as code.

use super::parse::Dir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Erd {
    /// None when the author left it to the page.
    pub dir: Option<Dir>,
    pub tables: Vec<Table>,
    pub relations: Vec<Relation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    id: String,
    /// The name as shown.
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The type; read, not shown.
    pub kind: String,
    pub name: String,
    /// `PK`, `FK`, `UK`, in the author's order.
    pub keys: Vec<String>,
    pub comment: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    pub from: usize,
    pub to: usize,
    pub from_end: End,
    pub to_end: End,
    pub label: Option<String>,
    pub dashed: bool,
}

/// How many rows of the table at this end belong to one at the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub many: bool,
    pub maybe_none: bool,
}

/// More than this is not a picture anyone reads; it shows as code.
const MAX_TABLES: usize = 40;
const MAX_FIELDS: usize = 400;

const SKIPPED: [&str; 6] = [
    "classDef ",
    "class ",
    "style ",
    "title ",
    "accTitle",
    "accDescr",
];

/// Parses a fenced block's body. `Err` says, in English, what could not be read.
pub fn parse(src: &str) -> Result<Erd, String> {
    let mut lines = src
        .lines()
        .map(|l| cut_comment(l).trim())
        .filter(|l| !l.is_empty());
    if lines.next() != Some("erDiagram") {
        return Err("not an entity-relationship diagram".into());
    }
    let mut erd = Erd {
        dir: None,
        tables: Vec::new(),
        relations: Vec::new(),
    };
    // The table whose `{ … }` is open.
    let mut open = None;
    for line in lines {
        let Some(table) = open else {
            open = erd.statement(line)?;
            continue;
        };
        let (field, rest) = match closing(line) {
            Some(at) => (line[..at].trim(), Some(line[at + 1..].trim())),
            None => (line, None),
        };
        if !field.is_empty() {
            erd.field(table, field)?;
        }
        if let Some(rest) = rest {
            open = None;
            if !rest.is_empty() {
                return Err(format!("cannot read: {rest}"));
            }
        }
    }
    if open.is_some() {
        return Err("a table without }".into());
    }
    let fields: usize = erd.tables.iter().map(|t| t.fields.len()).sum();
    if erd.tables.is_empty() || erd.tables.len() > MAX_TABLES || fields > MAX_FIELDS {
        return Err(format!("{} tables, {fields} fields", erd.tables.len()));
    }
    Ok(erd)
}

/// Where `sign` first stands outside quotes.
fn outside_quotes(line: &str, sign: &str) -> Option<usize> {
    let mut quoted = false;
    line.char_indices().find_map(|(i, c)| {
        quoted ^= c == '"';
        (!quoted && line[i..].starts_with(sign)).then_some(i)
    })
}

fn cut_comment(line: &str) -> &str {
    outside_quotes(line, "%%").map_or(line, |i| &line[..i])
}

fn closing(line: &str) -> Option<usize> {
    outside_quotes(line, "}")
}

impl Erd {
    /// Which way the tables run: beside each other, unless the author says otherwise.
    #[cfg(any(target_os = "macos", captain_desktop_linux))]
    pub(super) fn across(&self) -> Dir {
        self.dir.unwrap_or(Dir::Right)
    }

    /// Reads one line outside a table; returns the table it opens.
    fn statement(&mut self, line: &str) -> Result<Option<usize>, String> {
        if SKIPPED.iter().any(|k| line.starts_with(k)) {
            return Ok(None);
        }
        if let Some(dir) = line.strip_prefix("direction ") {
            self.dir = Some(match dir.trim() {
                "TB" | "TD" => Dir::Down,
                "BT" => Dir::Up,
                "LR" => Dir::Right,
                "RL" => Dir::Left,
                other => return Err(format!("unknown direction {other}")),
            });
            return Ok(None);
        }
        let (from, rest) = self.table(line)?;
        if rest.is_empty() {
            return Ok(None);
        }
        if let Some(body) = rest.strip_prefix('{') {
            let (fields, open) = match closing(body) {
                Some(at) if body[at + 1..].trim().is_empty() => (&body[..at], None),
                Some(_) => return Err(format!("cannot read: {line}")),
                None => (body, Some(from)),
            };
            let fields = fields.trim();
            if !fields.is_empty() {
                self.field(from, fields)?;
            }
            return Ok(open);
        }
        self.relation(from, rest)?;
        Ok(None)
    }

    /// The table that `line` starts with, and what follows its name.
    fn table<'a>(&mut self, line: &'a str) -> Result<(usize, &'a str), String> {
        let (id, rest) = if let Some(quoted) = line.strip_prefix('"') {
            quoted.split_once('"').ok_or("unclosed quote")?
        } else {
            let end = line
                .char_indices()
                .find(|&(i, c)| {
                    let word = c.is_alphanumeric() || c == '_' || c == '.';
                    // `a-b` is a name, `a--b` a relation.
                    let joins = c == '-' && line[i + 1..].starts_with(char::is_alphanumeric);
                    !word && !joins
                })
                .map_or(line.len(), |(i, _)| i);
            line.split_at(end)
        };
        if id.is_empty() {
            return Err(format!("expected a table: {line}"));
        }
        let mut rest = rest.trim_start();
        let mut name = None;
        if let Some(alias) = rest.strip_prefix('[') {
            let (alias, after) = alias.split_once(']').ok_or("unclosed [")?;
            name = Some(alias.trim().trim_matches('"').to_owned());
            rest = after.trim_start();
        }
        if let Some(class) = rest.strip_prefix(":::") {
            rest = class.trim_start_matches(|c: char| !c.is_whitespace() && c != '{');
        }
        let i = self
            .tables
            .iter()
            .position(|t| t.id == id)
            .unwrap_or_else(|| {
                self.tables.push(Table {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    fields: Vec::new(),
                });
                self.tables.len() - 1
            });
        if let Some(name) = name {
            self.tables[i].name = name;
        }
        Ok((i, rest.trim()))
    }

    /// `type name PK, FK "comment"`.
    fn field(&mut self, table: usize, line: &str) -> Result<(), String> {
        let (words, comment) = match line.split_once('"') {
            Some((words, comment)) => (
                words,
                comment
                    .trim_end()
                    .strip_suffix('"')
                    .ok_or("unclosed quote")?,
            ),
            None => (line, ""),
        };
        let mut words = words.split_whitespace();
        let (Some(kind), Some(name)) = (words.next(), words.next()) else {
            return Err(format!("a field needs a type and a name: {line}"));
        };
        let mut keys: Vec<String> = Vec::new();
        // `*id` is another way to say that it is the primary key.
        let starred = name.strip_prefix('*');
        if starred.is_some() {
            keys.push("PK".into());
        }
        for key in words.flat_map(|w| w.split(',')).filter(|k| !k.is_empty()) {
            if !matches!(key, "PK" | "FK" | "UK") {
                return Err(format!("cannot read {key} in: {line}"));
            }
            if !keys.iter().any(|k| k == key) {
                keys.push(key.to_owned());
            }
        }
        self.tables[table].fields.push(Field {
            kind: kind.to_owned(),
            name: starred.unwrap_or(name).to_owned(),
            keys,
            comment: comment.trim().to_owned(),
        });
        Ok(())
    }

    /// `||--o{ other : label`, after the first table.
    fn relation(&mut self, from: usize, rest: &str) -> Result<(), String> {
        let unread = || format!("cannot read: {rest}");
        let (Some(left), Some(line), Some(right)) = (rest.get(..2), rest.get(2..4), rest.get(4..6))
        else {
            return Err(unread());
        };
        let from_end = match left {
            "||" => (false, false),
            "|o" => (false, true),
            "}|" => (true, false),
            "}o" => (true, true),
            _ => return Err(unread()),
        };
        let to_end = match right {
            "||" => (false, false),
            "o|" => (false, true),
            "|{" => (true, false),
            "o{" => (true, true),
            _ => return Err(unread()),
        };
        let dashed = match line {
            "--" => false,
            ".." | ".-" | "-." => true,
            _ => return Err(unread()),
        };
        let (to, after) = self.table(rest[6..].trim_start())?;
        let label = match after.strip_prefix(':') {
            Some(label) => label.trim().trim_matches('"').trim(),
            None if after.is_empty() => "",
            None => return Err(unread()),
        };
        let end = |(many, maybe_none)| End { many, maybe_none };
        self.relations.push(Relation {
            from,
            to,
            from_end: end(from_end),
            to_end: end(to_end),
            label: (!label.is_empty()).then(|| label.to_owned()),
            dashed,
        });
        Ok(())
    }
}

#[cfg(test)]
#[path = "erd_tests.rs"]
pub(super) mod tests;
