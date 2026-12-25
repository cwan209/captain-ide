//! Reads the part of Mermaid's flowchart syntax that plans use: `flowchart`/`graph` with a
//! direction, nodes in the common shapes, `-->`/`---`/`-.->`/`==>` links with or without a label,
//! chains (`a --> b --> c`), `&` lists and `subgraph … end`. Styling statements (`classDef`,
//! `style`, `click`, …) are skipped. Anything else is an error, so the caller shows the block as
//! code instead of a half-drawn picture.

use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

/// Which way ranks run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Down,
    Up,
    Right,
    Left,
}

impl Dir {
    /// Left-right graphs lay out with width and height swapped.
    #[must_use]
    pub fn sideways(self) -> bool {
        matches!(self, Self::Right | Self::Left)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Box,
    Round,
    Stadium,
    Circle,
    Diamond,
    Hexagon,
    Cylinder,
    Slant,
    Flag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    /// Lines of the label; the id when the source gave none.
    pub label: Vec<String>,
    pub shape: Shape,
    /// Innermost subgraph the node was first named in.
    pub group: Option<usize>,
    /// The part of the plan that makes it, from 0: `box:::part2` is the second. It has its colour.
    pub part: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Solid,
    Dotted,
    Thick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: Option<String>,
    pub stroke: Stroke,
    pub arrow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: String,
    pub parent: Option<usize>,
    /// As [`Node::part`].
    pub part: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Graph {
    pub dir: Dir,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub groups: Vec<Group>,
}

/// More than this is not a picture anyone reads in a plan; it shows as code.
pub const MAX_NODES: usize = 120;

/// Parses a fenced block's body. `Err` says, in English, what could not be read.
pub fn parse(src: &str) -> Result<Graph, String> {
    let mut lines = src
        .lines()
        .map(|l| l.split("%%").next().unwrap_or("").trim())
        .filter(|l| !l.is_empty());
    let first = lines.next().ok_or("empty diagram")?;
    // `flowchart TD; a --> b` puts statements on the header line.
    let (header, inline) = first.split_once(';').unwrap_or((first, ""));
    let mut words = header.split_whitespace();
    if !matches!(words.next(), Some("flowchart" | "graph")) {
        return Err(format!("not a flowchart: {header}"));
    }
    let dir = match words.next() {
        None | Some("TD" | "TB" | "") => Dir::Down,
        Some("BT") => Dir::Up,
        Some("LR") => Dir::Right,
        Some("RL") => Dir::Left,
        Some(d) => return Err(format!("unknown direction {d}")),
    };
    let mut g = Graph {
        dir,
        nodes: Vec::new(),
        edges: Vec::new(),
        groups: Vec::new(),
    };
    let mut open: Vec<usize> = Vec::new();
    for line in std::iter::once(inline).chain(lines) {
        for stmt in split_statements(line) {
            statement(&mut g, &mut open, stmt)?;
        }
    }
    if g.nodes.is_empty() {
        return Err("no nodes".into());
    }
    if g.nodes.len() > MAX_NODES {
        return Err(format!("{} nodes, more than {MAX_NODES}", g.nodes.len()));
    }
    Ok(g)
}

const SKIPPED: [&str; 7] = [
    "classDef ",
    "class ",
    "style ",
    "linkStyle ",
    "click ",
    "direction ",
    "accTitle",
];

fn statement(g: &mut Graph, open: &mut Vec<usize>, stmt: &str) -> Result<(), String> {
    if stmt == "end" {
        return open
            .pop()
            .map(|_| ())
            .ok_or_else(|| "end without subgraph".into());
    }
    if SKIPPED.iter().any(|k| stmt.starts_with(k)) {
        return Ok(());
    }
    if let Some(rest) = stmt.strip_prefix("subgraph") {
        let title = subgraph_title(rest.trim());
        g.groups.push(Group {
            title,
            parent: open.last().copied(),
            part: None,
        });
        open.push(g.groups.len() - 1);
        return Ok(());
    }
    let mut c = Cursor { s: stmt, at: 0 };
    let mut prev = c.node_list(g, open.last().copied())?;
    loop {
        c.ws();
        if c.done() {
            return Ok(());
        }
        let link = c
            .link()
            .ok_or_else(|| format!("cannot read: {}", c.rest()))?;
        let next = c.node_list(g, open.last().copied())?;
        for &from in &prev {
            for &to in &next {
                g.edges.push(Edge {
                    from,
                    to,
                    label: link.label.clone(),
                    stroke: link.stroke,
                    arrow: link.arrow,
                });
            }
        }
        prev = next;
    }
}

/// `subgraph id [Title]`, `subgraph id["Title"]` or `subgraph Some title`.
fn subgraph_title(rest: &str) -> String {
    if let Some(open) = rest.find('[') {
        let inner = rest[open + 1..].trim_end_matches(']');
        return unquote(inner).to_owned();
    }
    unquote(rest).to_owned()
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

/// Splits on `;` outside quotes and brackets.
fn split_statements(line: &str) -> Vec<&str> {
    let (mut out, mut depth, mut quoted, mut start) = (Vec::new(), 0i32, false, 0);
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '[' | '(' | '{' if !quoted => depth += 1,
            ']' | ')' | '}' if !quoted => depth -= 1,
            ';' if !quoted && depth <= 0 => {
                out.push(line[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(line[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// `part1` is the first. Other classes are looks of the author's, which are not drawn.
fn part(class: &str) -> Option<u8> {
    class
        .strip_prefix("part")?
        .parse::<u8>()
        .ok()?
        .checked_sub(1)
}

struct Link {
    label: Option<String>,
    stroke: Stroke,
    arrow: bool,
}

/// Openers, longest first, with their closers.
const SHAPES: [(&str, &str, Shape); 12] = [
    ("([", "])", Shape::Stadium),
    ("[(", ")]", Shape::Cylinder),
    ("((", "))", Shape::Circle),
    ("{{", "}}", Shape::Hexagon),
    ("[/", "/]", Shape::Slant),
    ("[\\", "\\]", Shape::Slant),
    ("[/", "\\]", Shape::Slant),
    ("[\\", "/]", Shape::Slant),
    ("[", "]", Shape::Box),
    ("(", ")", Shape::Round),
    ("{", "}", Shape::Diamond),
    (">", "]", Shape::Flag),
];

/// Link closers after `-- text`, `-. text` or `== text`.
const CLOSERS: [&str; 6] = ["-->", "---", ".->", "-.-", "==>", "==="];

struct Cursor<'a> {
    s: &'a str,
    at: usize,
}

impl Cursor<'_> {
    fn rest(&self) -> &str {
        &self.s[self.at..]
    }

    fn done(&self) -> bool {
        self.at >= self.s.len()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn ws(&mut self) {
        let skip = self.rest().len() - self.rest().trim_start().len();
        self.at += skip;
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.rest().starts_with(p) {
            self.at += p.len();
            return true;
        }
        false
    }

    fn node_list(&mut self, g: &mut Graph, group: Option<usize>) -> Result<Vec<usize>, String> {
        let mut out = vec![self.node(g, group)?];
        loop {
            let save = self.at;
            self.ws();
            if self.eat("&") {
                self.ws();
                out.push(self.node(g, group)?);
            } else {
                self.at = save;
                return Ok(out);
            }
        }
    }

    fn node(&mut self, g: &mut Graph, group: Option<usize>) -> Result<usize, String> {
        self.ws();
        let id = self.id();
        if id.is_empty() {
            return Err(format!("expected a node: {}", self.rest()));
        }
        let shaped = self.shape()?;
        let part = self.eat(":::").then(|| part(&self.id())).flatten();
        let i = if let Some(i) = g.nodes.iter().position(|n| n.id == id) {
            i
        } else {
            g.nodes.push(Node {
                label: vec![id.clone()],
                id,
                shape: Shape::Box,
                group,
                part: None,
            });
            g.nodes.len() - 1
        };
        if let Some(n) = g.nodes.get_mut(i) {
            if n.group.is_none() {
                n.group = group;
            }
            n.part = part.or(n.part);
            if let Some((shape, label)) = shaped {
                n.shape = shape;
                n.label = label;
            }
        }
        Ok(i)
    }

    /// Letters, digits, `_`, any non-ASCII; `-` or `.` only between such characters, so `a-->b`
    /// stops at `a`.
    fn id(&mut self) -> String {
        let start = self.at;
        let mut chars = self.rest().char_indices().peekable();
        let word = |c: char| c.is_alphanumeric() || c == '_' || !c.is_ascii();
        let mut end = 0;
        while let Some((i, c)) = chars.next() {
            let joins = (c == '-' || c == '.') && end == i && i > 0;
            if word(c) || (joins && chars.peek().is_some_and(|&(_, n)| word(n))) {
                end = i + c.len_utf8();
            } else {
                break;
            }
        }
        self.at = start + end;
        self.s[start..start + end].to_owned()
    }

    fn shape(&mut self) -> Result<Option<(Shape, Vec<String>)>, String> {
        for (open, close, shape) in SHAPES {
            if !self.rest().starts_with(open) {
                continue;
            }
            let after = &self.rest()[open.len()..];
            let (text, used) = if let Some(q) = after.strip_prefix('"') {
                let end = q.find('"').ok_or("unclosed quote")?;
                if !q[end + 1..].starts_with(close) {
                    continue;
                }
                (&q[..end], end + 2 + close.len())
            } else {
                let Some(end) = after.find(close) else {
                    continue;
                };
                (&after[..end], end + close.len())
            };
            let label = label_lines(text);
            self.at += open.len() + used;
            return Ok(Some((shape, label)));
        }
        Ok(None)
    }

    fn link(&mut self) -> Option<Link> {
        let start = self.at;
        self.eat("<");
        let run: String = self
            .rest()
            .chars()
            .take_while(|c| matches!(c, '-' | '=' | '.'))
            .collect();
        if run.len() < 2 {
            self.at = start;
            return None;
        }
        self.at += run.len();
        let mut arrow = self.eat(">");
        if !arrow && (self.eat("x") || self.eat("o")) {
            arrow = true;
        }
        let stroke = if run.contains('=') {
            Stroke::Thick
        } else if run.contains('.') {
            Stroke::Dotted
        } else {
            Stroke::Solid
        };
        let mut label = None;
        if !arrow && matches!(run.as_str(), "--" | "==" | "-.") && self.peek() == Some(' ') {
            let rest = self.rest();
            let (pos, closer) = CLOSERS
                .iter()
                .filter_map(|c| rest.find(c).map(|p| (p, *c)))
                .min_by_key(|(p, _)| *p)?;
            label = Some(rest[..pos].trim().to_owned());
            self.at += pos + closer.len();
            let more = self
                .rest()
                .chars()
                .take_while(|c| matches!(c, '-' | '=' | '.'))
                .count();
            self.at += more;
            arrow = closer.ends_with('>') || self.eat(">");
        }
        self.ws();
        if self.eat("|") {
            let rest = self.rest();
            let end = rest.find('|')?;
            label = Some(unquote(&rest[..end]).to_owned());
            self.at += end + 1;
        }
        Some(Link {
            label: label.filter(|l| !l.is_empty()),
            stroke,
            arrow,
        })
    }
}

/// `<br>` and `\n` break lines; surrounding backticks (Mermaid's Markdown strings) go.
fn label_lines(text: &str) -> Vec<String> {
    let t = unquote(text);
    let t = t
        .strip_prefix('`')
        .and_then(|t| t.strip_suffix('`'))
        .unwrap_or(t);
    let t = t
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("\\n", "\n");
    t.lines().flat_map(|l| wrapped(l.trim(), WIDEST)).collect()
}

/// About the 200 px at which Mermaid breaks a label. In one line, a sentence in one box made the
/// whole picture so wide that nothing in it could be read (12/24).
const WIDEST: usize = 36;

/// `line` in lines of at most `widest` columns, broken between words where there are any.
pub(super) fn wrapped(line: &str, widest: usize) -> Vec<String> {
    let push = |out: &mut Vec<String>, c| {
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    };
    let mut out = vec![String::new()];
    let mut used = 0;
    for word in line.split(' ') {
        if used > 0 && used + 1 + word.width() > widest {
            out.push(String::new());
            used = 0;
        } else if used > 0 {
            push(&mut out, ' ');
            used += 1;
        }
        for c in word.chars() {
            let wide = c.width().unwrap_or(0);
            if used + wide > widest {
                out.push(String::new());
                used = 0;
            }
            push(&mut out, c);
            used += wide;
        }
    }
    out
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
