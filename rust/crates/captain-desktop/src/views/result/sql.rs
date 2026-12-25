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
const DOWN: [&str; 4] = [
    "+goose down",
    "migrate:down",
    "+migrate down",
    "down migration",
];

/// The tables there are once these files ran, in this order.
#[must_use]
pub fn tables<'a>(files: impl IntoIterator<Item = &'a str>) -> Vec<Table> {
    let mut out = Vec::new();
    for sql in files {
        for statement in statements(&tokens(up(sql))) {
            apply(statement, &mut out);
        }
    }
    out
}

/// Split at each `;`, and at the `GO` between two statements of SQL Server.
fn statements(t: &[Token]) -> Vec<&[Token]> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, 0);
    for (i, x) in t.iter().enumerate() {
        match x {
            Token::Sign('(') => depth += 1,
            Token::Sign(')') => depth -= 1,
            _ => {}
        }
        if *x == Token::Sign(';') || depth == 0 && x.is("go") {
            out.push(&t[from..i]);
            (depth, from) = (0, i + 1);
        }
    }
    out.push(&t[from..]);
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
            let (inside, r) = if c == '\'' {
                (String::new(), text_end(after))
            } else {
                quoted(after, end)
            };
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

/// What follows a text. MySQL writes `it\'s`, but elsewhere `'\'` is a whole text: the quote is part
/// of the text only where another word goes on right after it.
fn text_end(s: &str) -> &str {
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('\'') {
        let escaped = before.ends_with('\\') && after.starts_with(char::is_alphanumeric);
        if let Some(more) = after.strip_prefix('\'') {
            rest = more;
        } else if escaped {
            rest = after;
        } else {
            return after;
        }
    }
    ""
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
        let t = skip(&t[1..], &["or", "replace", "global", "local", "unlogged"]);
        // A temporary table is gone when the file has run.
        let Some((_, t)) = t.split_first().filter(|(w, _)| w.is("table")) else {
            return;
        };
        if let Some((name, rest)) = table_name(skip(t, &["if", "not", "exists"])) {
            // `PARTITION OF`, `AS SELECT`: the first brackets there hold no columns.
            let own = rest.first() == Some(&Token::Sign('('));
            let columns = body(rest).filter(|_| own).map(columns).unwrap_or_default();
            if !columns.is_empty() && place(out, &name).is_none() {
                out.push(Table { name, columns });
            }
        }
    } else if verb.is("drop") && t.get(1).is_some_and(|w| w.is("table")) {
        for part in parts(skip(&t[2..], &["if", "exists"])) {
            if let Some(at) = table_name(part).and_then(|(name, _)| place(out, &name)) {
                out.remove(at);
            }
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
        let Some((verb, what)) = part.split_first() else {
            continue;
        };
        let columns = &mut out[at].columns;
        if verb.is("add") {
            line(skip(what, &["column", "if", "not", "exists"]), columns);
            continue;
        }
        let what = skip(what, &["column", "if", "exists"]);
        let Some(name) = what.first().and_then(Token::name) else {
            continue;
        };
        let Some(i) = columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        if verb.is("drop") {
            columns.remove(i);
        } else if verb.is("rename") {
            if let Some(new) = what.get(2).and_then(Token::name) {
                new.clone_into(&mut columns[i].name);
            }
        } else if verb.is("alter") {
            alter_column(&what[1..], &mut columns[i]);
        } else if verb.is("modify") || verb.is("change") {
            // MySQL says the whole column again; its keys stay.
            let mut again = Vec::new();
            line(&what[usize::from(verb.is("change"))..], &mut again);
            if let Some(new) = again.pop() {
                let old = &columns[i];
                columns[i] = Column {
                    primary: old.primary,
                    unique: old.unique || new.unique,
                    required: old.primary || new.required,
                    to: old.to.clone(),
                    ..new
                };
            }
        }
    }
}

/// `SET NOT NULL`, `DROP NOT NULL`, `[SET DATA] TYPE bigint`.
fn alter_column(t: &[Token], c: &mut Column) {
    let not_null = t.len() == 3 && t[1].is("not") && t[2].is("null");
    if not_null {
        c.required = t[0].is("set");
    } else if let [w, kind, ..] = skip(t, &["set", "data"])
        && w.is("type")
        && let Some(kind) = kind.name()
    {
        c.kind = kind.to_lowercase();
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
