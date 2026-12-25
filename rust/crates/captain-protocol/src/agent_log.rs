//! What an agent said and ran, from its log of it, one JSON object a line: a verifier's output,
//! fed piece by piece while it works, or the session file of any agent. Not part of the protocol, but
//! the daemon, `capi` and the desktop app read it, and this is the crate they share. The format is
//! the agent's own, Claude's here, Codex's in `codex` and agy's in `gemini`, so every field is optional and a line that
//! does not fit is skipped.

use serde_json::Value;

mod codex;
mod gemini;
pub mod told;

/// How much of one command's output is kept: its end, where a test run says how it went.
const OUT: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// What the verifier wrote between its commands.
    Note(String),
    Step(Step),
    /// It ended on an error, in Claude's words.
    Failed(String),
}

/// One thing it ran or read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step {
    id: String,
    /// `Bash`, `Read`, `Grep`…
    pub tool: String,
    /// The whole command, or the path or pattern.
    pub what: String,
    /// Why, in the verifier's own few words.
    pub why: Option<String>,
    /// The end of what it printed.
    pub out: String,
    /// The output was longer than is kept.
    pub cut: bool,
    /// `None` while it runs.
    pub ok: Option<bool>,
    code: Option<i32>,
    pub start: Option<i64>,
    pub end: Option<i64>,
}

impl Step {
    /// The command that hands in the verdict: the last thing a verifier does.
    #[must_use]
    pub fn is_verdict(&self) -> bool {
        self.tool == "Bash" && self.what.contains(" verdict record ")
    }

    /// The criteria it says it is at, from 1: `[2] run the tests`, `Criterion 2: run the tests`,
    /// and for one command that checks several `[1] [2] [3]`, `[1, 3]` or `[1-3]`.
    #[must_use]
    pub fn criteria(&self) -> Vec<usize> {
        criteria(self.why.as_deref().unwrap_or_default()).0
    }

    /// The exit code of a command that failed, where Claude said it.
    #[must_use]
    pub const fn code(&self) -> Option<i32> {
        self.code
    }

    /// Why, without the numbers of the criteria.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        let rest = criteria(self.why.as_deref()?).1;
        (!rest.is_empty()).then_some(rest)
    }
}

/// The numbers a line starts with, and what follows them.
fn criteria(why: &str) -> (Vec<usize>, &str) {
    let (mut all, mut rest) = (Vec::new(), why.trim());
    while let Some((more, after)) = numbers(rest) {
        all.extend(more);
        rest = after;
    }
    all.sort_unstable();
    all.dedup();
    (all, rest)
}

/// One `[2]`, `[1, 3]`, `[1-3]` or `Criterion 2`, and what follows it.
fn numbers(why: &str) -> Option<(Vec<usize>, &str)> {
    let (number, rest) = if let Some(r) = why.strip_prefix('[') {
        r.split_once(']')?
    } else {
        let r = why
            .strip_prefix("Criterion ")
            .or_else(|| why.strip_prefix("criterion "))?;
        r.split_at(r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len()))
    };
    let one = |n: &str| {
        n.trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..100).contains(n))
    };
    let mut all = Vec::new();
    for part in number.split(',') {
        match part.split_once('-') {
            Some((from, to)) => all.extend(one(from)?..=one(to)?),
            None => all.push(one(part)?),
        }
    }
    Some((all, rest.trim_start_matches([':', '.', ' ', '-'])))
}

/// Seconds since 1970 of a timestamp: the protocol's (`2026-12-19T06:56:23.866Z`), or an agent's own
/// with the offset of its time zone (`2026-12-19T17:56:23+11:00`).
#[must_use]
pub fn unix_seconds(t: &str) -> Option<i64> {
    let num = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Days from the civil date (H. Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset(t.get(19..)?)?)
}

/// The seconds that `+11:00` behind a time, and maybe behind its fraction, is ahead of UTC.
fn offset(rest: &str) -> Option<i64> {
    let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if zone.is_empty() {
        return Some(0);
    }
    let (sign, zone) = match zone.split_at_checked(1)? {
        ("Z", "") => return Some(0),
        ("+", zone) => (1, zone),
        ("-", zone) => (-1, zone),
        _ => return None,
    };
    let (h, m) = zone.split_once(':')?;
    Some(sign * (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60))
}

/// What was read of one log so far.
#[derive(Debug, Clone, Default)]
pub struct Log {
    pub items: Vec<Item>,
    /// The start of a line whose end has not come yet.
    rest: Vec<u8>,
    /// Lines from before then, in seconds since 1970, are passed over.
    since: i64,
    /// Lines from after then too.
    until: Option<i64>,
}

impl Log {
    /// A log that also holds what earlier and later runs of the same session did. `until`: `None`
    /// for a run that is not over.
    #[must_use]
    pub fn between(since: i64, until: Option<i64>) -> Self {
        Self {
            since,
            until,
            ..Self::default()
        }
    }

    /// The next bytes of the log. Whether they said anything new.
    pub fn push(&mut self, bytes: &[u8]) -> bool {
        self.rest.extend_from_slice(bytes);
        let Some(end) = self.rest.iter().rposition(|b| *b == b'\n') else {
            return false;
        };
        let after = self.rest.split_off(end + 1);
        let lines = std::mem::replace(&mut self.rest, after);
        let mut news = false;
        for line in lines.split(|b| *b == b'\n') {
            // The daemon's marks for a start and a stop may stand before the object.
            let Some(at) = line.iter().position(|b| *b == b'{') else {
                continue;
            };
            if let Ok(v) = serde_json::from_slice::<Value>(&line[at..]) {
                news |= self.line(&v);
            }
        }
        news
    }

    /// The criteria it was last at.
    #[must_use]
    pub fn at(&self) -> Vec<usize> {
        let last = self.items.iter().rev().find_map(|i| match i {
            Item::Step(s) => Some(s.criteria()).filter(|c| !c.is_empty()),
            _ => None,
        });
        last.unwrap_or_default()
    }

    fn line(&mut self, v: &Value) -> bool {
        let at = text(v, "timestamp").or_else(|| text(v, "created_at"));
        let at = at.and_then(unix_seconds);
        let parts = v.pointer("/message/content").and_then(Value::as_array);
        // What an agent of its own does is that agent's story.
        let inner = v.get("isSidechain").and_then(Value::as_bool) == Some(true);
        if at.is_some_and(|at| at < self.since || self.until.is_some_and(|until| at > until)) {
            return false;
        }
        if v.get("step_index").is_some() {
            return self.gemini_line(v, at);
        }
        if let Some(payload) = v.get("payload") {
            let item = codex::item(payload, at);
            let news = item.is_some();
            self.items.extend(item);
            return news;
        }
        if inner || text(v, "parent_tool_use_id").is_some() {
            return false;
        }
        match text(v, "type") {
            Some("assistant") => {
                let before = self.items.len();
                for p in parts.into_iter().flatten() {
                    match text(p, "type") {
                        Some("text") => self.note(text(p, "text").unwrap_or_default()),
                        Some("tool_use") => self.items.push(Item::Step(step(p, at))),
                        _ => {}
                    }
                }
                self.items.len() > before
            }
            Some("user") => parts.into_iter().flatten().fold(false, |news, p| {
                (text(p, "type") == Some("tool_result") && self.result(p, at)) | news
            }),
            Some("result") if v.get("is_error").and_then(Value::as_bool) == Some(true) => {
                let why = text(v, "result").or_else(|| text(v, "subtype"));
                let why = why.unwrap_or("error").trim().to_owned();
                // It said so itself just before.
                self.items
                    .pop_if(|i| matches!(i, Item::Note(n) if *n == why));
                self.items.push(Item::Failed(why));
                true
            }
            _ => false,
        }
    }

    fn note(&mut self, said: &str) {
        let said = said.trim();
        if !said.is_empty() {
            self.items.push(Item::Note(said.to_owned()));
        }
    }

    fn result(&mut self, p: &Value, at: Option<i64>) -> bool {
        let id = text(p, "tool_use_id").unwrap_or_default();
        let step = self.items.iter_mut().rev().find_map(|i| match i {
            Item::Step(s) if s.id == id && s.ok.is_none() => Some(s),
            _ => None,
        });
        let Some(step) = step else {
            return false;
        };
        step.ok = Some(p.get("is_error").and_then(Value::as_bool) != Some(true));
        step.end = at;
        let mut out = printed(p.get("content"));
        // Claude puts the code of a command that failed on a line above its output.
        if step.ok == Some(false) {
            let (first, rest) = out.split_once('\n').unwrap_or((&out, ""));
            let code = first.strip_prefix("Exit code ");
            step.code = code.and_then(|n| n.trim().parse().ok());
            if step.code.is_some() {
                out = rest.to_owned();
            }
        }
        (step.out, step.cut) = tail(out.trim_end());
        true
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn step(p: &Value, at: Option<i64>) -> Step {
    let input = p.get("input").unwrap_or(&Value::Null);
    let subject = ["command", "file_path", "pattern", "path", "url"];
    let mut what = subject
        .iter()
        .find_map(|k| text(input, k))
        .unwrap_or_default()
        .trim()
        .to_owned();
    // Where a search looks.
    if let (Some(_), Some(path)) = (text(input, "pattern"), text(input, "path")) {
        what = format!("{what} · {path}");
    }
    Step {
        id: text(p, "id").unwrap_or_default().to_owned(),
        tool: text(p, "name").unwrap_or("tool").to_owned(),
        what,
        why: text(input, "description").map(|d| d.trim().to_owned()),
        start: at,
        ..Step::default()
    }
}

/// A result is a text, or parts of which only the texts can be shown.
fn printed(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let texts: Vec<&str> = parts.iter().filter_map(|p| text(p, "text")).collect();
            texts.join("\n")
        }
        _ => String::new(),
    }
}

/// The end of `s`, from the start of a line where that is near, without colour codes.
fn tail(s: &str) -> (String, bool) {
    let s = plain(s);
    if s.len() <= OUT {
        return (s, false);
    }
    let mut from = s.len() - OUT;
    while !s.is_char_boundary(from) {
        from += 1;
    }
    let end = &s[from..];
    let line = end.find('\n').filter(|at| *at < OUT / 10);
    (end[line.map_or(0, |at| at + 1)..].to_owned(), true)
}

/// Without what a program prints to colour its text.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                // Up to the letter that ends the code.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(v: &Value) -> Vec<u8> {
        format!("{v}\n").into_bytes()
    }

    fn call(id: &str, name: &str, input: &Value) -> Vec<u8> {
        line(
            &json!({"type": "assistant", "timestamp": "2026-12-24T06:00:00.000Z",
            "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}),
        )
    }

    fn answer(id: &str, content: &Value, failed: bool) -> Vec<u8> {
        line(
            &json!({"type": "user", "timestamp": "2026-12-24T06:00:07.000Z",
            "message": {"content": [{"type": "tool_result", "tool_use_id": id,
                "content": content, "is_error": failed}]}}),
        )
    }

    fn steps(l: &Log) -> Vec<&Step> {
        l.items
            .iter()
            .filter_map(|i| match i {
                Item::Step(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_command_shows_while_it_runs_and_then_with_its_result() {
        let mut l = Log::default();
        assert!(
            !l.push(b"\x1b]7502;captain-start\x07{\"type\":\"system\",\"subtype\":\"init\"}\n")
        );
        l.push(&line(&json!({"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "hm"}, {"type": "text", "text": "I run the tests. "}]}})));
        let input = json!({"command": "cargo test", "description": "[2] Run the tests"});
        assert!(l.push(&call("a", "Bash", &input)));
        assert_eq!(l.items[0], Item::Note("I run the tests.".into()));
        assert_eq!(steps(&l)[0].ok, None);
        assert_eq!(l.at(), [2]);
        assert_eq!(steps(&l)[0].reason(), Some("Run the tests"));
        assert!(l.push(&answer(
            "a",
            &json!("Exit code 101\n\u{1b}[31m1 failed\u{1b}[0m\n"),
            true
        )));
        let s = steps(&l)[0];
        assert_eq!((s.ok, s.out.as_str()), (Some(false), "1 failed"));
        assert_eq!(s.code(), Some(101));
        assert_eq!(s.end.zip(s.start).map(|(e, s)| e - s), Some(7));
    }

    /// The daemon hands out bytes, not lines.
    #[test]
    fn a_line_cut_anywhere_is_read_once_it_is_whole() {
        let whole = [
            call("a", "Read", &json!({"file_path": "/w/说明.md"})),
            answer(
                "a",
                &json!([{"type": "text", "text": "好"}, {"type": "image"}]),
                false,
            ),
        ]
        .concat();
        let mut l = Log::default();
        for b in &whole {
            l.push(&[*b]);
        }
        let s = steps(&l);
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].what.as_str(), s[0].out.as_str()),
            ("/w/说明.md", "好")
        );
    }

    #[test]
    fn a_long_output_keeps_its_end() {
        let mut l = Log::default();
        l.push(&call("a", "Bash", &json!({"command": "make"})));
        let long = format!("{}\nall 9 passed", "一行输出\n".repeat(5000));
        l.push(&answer("a", &json!(long), false));
        let s = steps(&l)[0];
        assert!(s.cut && s.out.len() <= OUT && s.out.starts_with('一'));
        assert!(s.out.ends_with("all 9 passed"));
    }

    #[test]
    fn junk_and_another_agents_lines_say_nothing() {
        let mut l = Log::default();
        assert!(!l.push(b"not json\n{broken\n[1]\n{\"type\":\"assistant\"}\n\n"));
        assert!(!l.push(&line(
            &json!({"type": "assistant", "parent_tool_use_id": "x",
            "message": {"content": [{"type": "text", "text": "inner"}]}})
        )));
        assert!(!l.push(&answer("unknown", &json!("x"), false)));
        assert!(l.items.is_empty());
    }

    #[test]
    fn an_error_that_ended_it_is_said_once() {
        let mut l = Log::default();
        l.push(&line(&json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "Not signed in"}]}})));
        l.push(&line(
            &json!({"type": "result", "is_error": true, "result": "Not signed in"}),
        ));
        assert_eq!(l.items, [Item::Failed("Not signed in".into())]);
        assert!(!l.push(&line(
            &json!({"type": "result", "is_error": false, "result": "ok"})
        )));
    }

    #[test]
    fn the_criterion_is_read_only_where_it_is_said() {
        let of = |why: &str| {
            let s = Step {
                why: Some(why.into()),
                ..Step::default()
            };
            (s.criteria(), s.reason().map(str::to_owned))
        };
        let look = || Some("look".to_owned());
        assert_eq!(of("[3] look"), (vec![3], look()));
        assert_eq!(of("Criterion 12: look"), (vec![12], look()));
        assert_eq!(of("[2]"), (vec![2], None));
        // One command for several (real Claude, 12/24).
        for several in [
            "[1] [2] [3] look",
            "[1][2][3]: look",
            "[1, 2, 3] look",
            "[1-3] look",
        ] {
            assert_eq!(of(several), (vec![1, 2, 3], look()), "{several}");
        }
        for no in [
            "Check 3 files",
            "[all] look",
            "[0] x",
            "Criterion one",
            "[1-9999] x",
        ] {
            assert_eq!(of(no), (vec![], Some(no.into())));
        }
    }
}
