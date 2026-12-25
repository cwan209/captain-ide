//! Reads the tables out of a repository's own `CREATE TABLE` statements, whichever database they
//! are for: names, columns, keys and what points where. Anything else in the file is passed over.
//! Platform-free.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Its type's first word, in small letters.
    pub kind: String,
    pub primary: bool,
    pub unique: bool,
    pub required: bool,
    /// The table it points at.
    pub to: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A keyword, a type or a name without quotes.
    Word(String),
    /// A name in quotes: never a keyword.
    Name(String),
    Text,
    Sign(char),
}

impl Token {
    fn is(&self, word: &str) -> bool {
        matches!(self, Self::Word(w) if w.eq_ignore_ascii_case(word))
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Word(n) | Self::Name(n) => Some(n),
            _ => None,
        }
    }
}

/// What a migration tool runs to take the change back stands in the same file, below such a line.
const DOWN: [&str; 3] = ["+goose down", "migrate:down", "+migrate down"];

/// The tables there are once these files ran, in this order.
#[must_use]
pub fn tables<'a>(files: impl IntoIterator<Item = &'a str>) -> Vec<Table> {
    let mut out = Vec::new();
    for sql in files {
        for statement in tokens(up(sql)).split(|t| *t == Token::Sign(';')) {
            apply(statement, &mut out);
        }
    }
    out
}

fn up(sql: &str) -> &str {
    let mut at = 0;
    for line in sql.split_inclusive('\n') {
        let line_is = line.trim().to_ascii_lowercase();
        if line_is.starts_with("--") && DOWN.iter().any(|d| line_is.contains(d)) {
            return &sql[..at];
        }
        at += line.len();
    }
    sql
}

fn tokens(sql: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = sql;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        rest = if rest.starts_with("--") {
            rest.split_once('\n').map_or("", |(_, r)| r)
        } else if rest.starts_with("/*") {
            rest.split_once("*/").map_or("", |(_, r)| r)
        } else if c.is_whitespace() {
            after
        } else if let Some(end) = match c {
            '\'' | '"' | '`' => Some(c),
            '[' => Some(']'),
            _ => None,
        } {
            let (inside, r) = quoted(after, end);
            out.push(if c == '\'' {
                Token::Text
            } else {
                Token::Name(inside)
            });
            r
        } else if let Some(tag) = dollar(rest) {
            out.push(Token::Text);
            rest[tag.len()..].split_once(tag).map_or("", |(_, r)| r)
        } else {
            let word = |c: char| c.is_alphanumeric() || c == '_';
            let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
            if end == 0 {
                out.push(Token::Sign(c));
                after
            } else {
                out.push(Token::Word(rest[..end].to_owned()));
                &rest[end..]
            }
        };
    }
    out
}

/// Up to `end`; a doubled one is part of the text.
fn quoted(s: &str, end: char) -> (String, &str) {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once(end) {
        out.push_str(before);
        let Some(more) = after.strip_prefix(end) else {
            return (out, after);
        };
        out.push(end);
        rest = more;
    }
    (out + rest, "")
}

/// `$$` or `$body$`, which open the text of a function.
fn dollar(s: &str) -> Option<&str> {
    let inside = s.strip_prefix('$')?;
    let end = inside.find('$')?;
    let tag = &inside[..end];
    let named = tag.chars().all(|c| c.is_alphanumeric() || c == '_');
    named.then(|| &s[..end + 2])
}

/// Skips `words`, each where it is there.
fn skip<'a>(mut t: &'a [Token], words: &[&str]) -> &'a [Token] {
    for w in words {
        if t.first().is_some_and(|x| x.is(w)) {
            t = &t[1..];
        }
    }
    t
}

/// `public."users"` → `users`, and what follows.
fn table_name(t: &[Token]) -> Option<(String, &[Token])> {
    let (mut name, mut rest) = (t.first()?.name()?, &t[1..]);
    while let [Token::Sign('.'), next, after @ ..] = rest {
        (name, rest) = (next.name()?, after);
    }
    Some((name.to_owned(), rest))
}

fn apply(t: &[Token], out: &mut Vec<Table>) {
    let Some(verb) = t.first() else { return };
    let place =
        |out: &[Table], name: &str| out.iter().position(|t| t.name.eq_ignore_ascii_case(name));
    if verb.is("create") {
        let t = skip(&t[1..], &["global", "local", "unlogged"]);
        // A temporary table is gone when the file has run.
        let Some((_, t)) = t.split_first().filter(|(w, _)| w.is("table")) else {
            return;
        };
        if let Some((name, rest)) = table_name(skip(t, &["if", "not", "exists"])) {
            let columns = body(rest).map(columns).unwrap_or_default();
            if !columns.is_empty() && place(out, &name).is_none() {
                out.push(Table { name, columns });
            }
        }
    } else if verb.is("drop") && t.get(1).is_some_and(|w| w.is("table")) {
        let found = table_name(skip(&t[2..], &["if", "exists"]));
        if let Some(at) = found.and_then(|(name, _)| place(out, &name)) {
            out.remove(at);
        }
    } else if verb.is("alter") && t.get(1).is_some_and(|w| w.is("table")) {
        let Some((name, change)) = table_name(skip(&t[2..], &["if", "exists", "only"])) else {
            return;
        };
        if let Some(at) = place(out, &name) {
            alter(at, change, out);
        }
    }
}

fn alter(at: usize, change: &[Token], out: &mut [Table]) {
    if let [rename, to, new, ..] = change
        && rename.is("rename")
        && to.is("to")
    {
        if let Some(new) = new.name() {
            let old = std::mem::replace(&mut out[at].name, new.to_owned());
            for c in out.iter_mut().flat_map(|t| &mut t.columns) {
                if c.to.as_deref() == Some(&*old) {
                    c.to = Some(new.to_owned());
                }
            }
        }
        return;
    }
    for part in parts(change) {
        let Some((_, added)) = part.split_first().filter(|(w, _)| w.is("add")) else {
            continue;
        };
        let added = skip(added, &["column", "if", "not", "exists"]);
        line(added, &mut out[at].columns);
    }
}

/// What stands between the first `(` and its `)`.
fn body(t: &[Token]) -> Option<&[Token]> {
    let start = t.iter().position(|x| *x == Token::Sign('('))? + 1;
    let mut depth = 1;
    for (i, x) in t.iter().enumerate().skip(start) {
        match x {
            Token::Sign('(') => depth += 1,
            Token::Sign(')') => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(&t[start..i]);
        }
    }
    None
}

/// Split at the commas outside brackets.
fn parts(t: &[Token]) -> Vec<&[Token]> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, 0);
    for (i, x) in t.iter().enumerate() {
        match x {
            Token::Sign('(') => depth += 1,
            Token::Sign(')') => depth -= 1,
            Token::Sign(',') if depth == 0 => {
                out.push(&t[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&t[from..]);
    out
}

fn columns(t: &[Token]) -> Vec<Column> {
    let mut out = Vec::new();
    for part in parts(t) {
        line(part, &mut out);
    }
    out
}

/// One line of a table: a column, or a rule about some of those above it.
fn line(t: &[Token], out: &mut Vec<Column>) {
    let mut t = t;
    if t.first().is_some_and(|w| w.is("constraint")) {
        t = t.get(2..).unwrap_or_default();
    }
    let Some(first) = t.first() else { return };
    let two = |a: &str, b: &str| first.is(a) && t.get(1).is_some_and(|w| w.is(b));
    let named = || -> Vec<&str> {
        let inside = body(t).unwrap_or_default();
        let firsts = parts(inside).into_iter().filter_map(<[Token]>::first);
        firsts.filter_map(Token::name).collect()
    };
    let one = |out: &mut Vec<Column>, name: &str, f: &dyn Fn(&mut Column)| {
        let found = out.iter_mut().find(|c| c.name.eq_ignore_ascii_case(name));
        if let Some(c) = found {
            f(c);
        }
    };
    if two("primary", "key") {
        for name in named() {
            one(out, name, &|c| (c.primary, c.required) = (true, true));
        }
    } else if two("foreign", "key") {
        let to = target(t);
        for name in named() {
            one(out, name, &|c| c.to.clone_from(&to));
        }
    } else if first.is("unique") {
        // Two columns that are unique together are not unique each.
        if let [name] = named()[..] {
            one(out, name, &|c| c.unique = true);
        }
    } else if ![
        "check", "exclude", "like", "index", "key", "fulltext", "spatial",
    ]
    .iter()
    .any(|w| first.is(w))
        && let Some(name) = first.name()
    {
        let rules = &t[1..];
        let has = |a: &str, b: &str| rules.windows(2).any(|w| w[0].is(a) && w[1].is(b));
        let primary = has("primary", "key");
        out.push(Column {
            name: name.to_owned(),
            kind: rules
                .first()
                .and_then(Token::name)
                .map_or_else(|| "any".into(), str::to_lowercase),
            primary,
            unique: rules.iter().any(|w| w.is("unique")),
            required: primary || has("not", "null"),
            to: target(rules),
        });
    }
}

/// The table after `REFERENCES`.
fn target(t: &[Token]) -> Option<String> {
    let at = t.iter().position(|w| w.is("references"))?;
    table_name(&t[at + 1..]).map(|(name, _)| name)
}

#[cfg(test)]
#[path = "sql_tests.rs"]
mod tests;
