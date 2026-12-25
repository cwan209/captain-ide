//! A plan handed in by parts (protocol 1.44): the goal, each decision with its reason and the other
//! options (1.54), each risk. The page gives every part its own look (Luke 12/22: "主次不分，字体都一样"). // lang: as-is
//! PLAN.md holds the parts word for word, so each is found there and comments anchor as in prose.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::anchor::spans;
use super::data::{Field, PlanData};
use super::pieces::{cut, without};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Snippet {
    pub path: Option<String>,
    pub code: String,
}

/// What every option of a decision answers, a row each when they stand side by side.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Details {
    pub does: Option<String>,
    pub pros: Option<String>,
    pub cons: Option<String>,
    pub effort: Option<String>,
    pub changes: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Alternative {
    pub choice: String,
    /// The page of the mockup that shows it.
    pub page: Option<String>,
    #[serde(flatten)]
    pub details: Details,
    pub snippet: Option<Snippet>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Decision {
    pub question: Option<String>,
    /// The part or subtask it is about, as its author wrote it. Looked for in this tree only.
    pub task: Option<String>,
    pub background: Option<String>,
    pub choice: String,
    /// The page of the mockup that shows `choice`.
    pub page: Option<String>,
    pub why: String,
    pub alternative: Option<String>,
    pub snippet: Option<Snippet>,
    pub alternative_snippet: Option<Snippet>,
    pub details: Details,
    pub alternatives: Vec<Alternative>,
}

/// One option of a decision, however the plan wrote it down.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub name: &'a str,
    pub page: Option<&'a str>,
    pub details: Option<&'a Details>,
    pub snippet: Option<&'a Snippet>,
}

impl Decision {
    /// The options in the order of the file, the plan's own first. One alone: nothing to choose.
    #[must_use]
    pub fn sides(&self) -> Vec<Side<'_>> {
        let mut out = vec![Side {
            name: &self.choice,
            page: self.page.as_deref(),
            details: Some(&self.details),
            snippet: self.snippet.as_ref(),
        }];
        out.extend(self.alternative.as_deref().map(|name| Side {
            name,
            page: None,
            details: None,
            snippet: self.alternative_snippet.as_ref(),
        }));
        out.extend(self.alternatives.iter().map(|a| Side {
            name: &a.choice,
            page: a.page.as_deref(),
            details: Some(&a.details),
            snippet: a.snippet.as_ref(),
        }));
        out
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Risk {
    pub what: String,
    pub consequence: String,
    pub guard: Option<String>,
}

/// How something works, in words and as a Mermaid drawing.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Picture {
    pub text: String,
    pub drawing: Option<String>,
}

/// The introduction (protocol 1.61).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Opening {
    pub problem: String,
    pub today: Option<Picture>,
    pub after: Option<Picture>,
    pub approach: Option<String>,
    pub left_out: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Parts {
    pub goal: String,
    pub background: Option<String>,
    pub opening: Option<Opening>,
    pub facts: Vec<String>,
    /// Sites that approving the plan allows agents to act on.
    pub browser_hosts: Vec<String>,
    pub decisions: Vec<Decision>,
    pub risks: Vec<Risk>,
    pub notes: Option<String>,
}

/// One answer of an option: its place in the comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Name,
    Does,
    Pros,
    Cons,
    Effort,
    Changes,
    Code,
}

/// What a piece of the text is; the number says of which decision or risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Prose, in the order of the file.
    Text,
    Title,
    Goal,
    Background,
    Facts,
    BrowserHosts,
    Problem,
    Today,
    TodayDrawing,
    After,
    AfterDrawing,
    Approach,
    /// One thing left out on purpose.
    LeftOut(usize),
    Question(usize),
    /// What there is to know before choosing.
    About(usize),
    Why(usize),
    /// Of a decision's option, the plan's own being the first.
    Side(usize, usize, Cell),
    Risk(usize),
    Consequence(usize),
    Guard(usize),
    Notes,
    /// The task's own brief and done-when.
    Brief,
}

/// What core puts between two things left out (`captain-core` `plans/opening.rs`).
const LEFT_OUT_GAP: &str = " · "; // lang: as-is

/// Walks the prose from part to part.
struct Finder<'a> {
    prose: &'a str,
    base: usize,
    at: usize,
    out: Vec<(What, Range<usize>)>,
}

impl Finder<'_> {
    /// The next `open` + `text` + `close` that ends its line. `None` when the prose does not have
    /// it: the parts are then of another version than the text.
    fn next(&mut self, open: &str, text: &str, close: &str) -> Option<Range<usize>> {
        let want = format!("{open}{text}{close}");
        let rest = self.prose.get(self.at..)?;
        let hit = rest.match_indices(&want).map(|(i, _)| i).find(|i| {
            let end = &rest[i + want.len()..];
            end.is_empty() || end.starts_with('\n')
        })?;
        let from = self.at + hit + open.len();
        self.at = from + text.len();
        Some(from..self.at)
    }

    fn keep(&mut self, what: What, r: &Range<usize>) {
        self.out
            .push((what, self.base + r.start..self.base + r.end));
    }

    fn line(&mut self, what: What, text: &str) -> Option<()> {
        let r = self.next("\n", text, "")?;
        self.keep(what, &r);
        Some(())
    }

    /// A paragraph that core starts with a word of its own, which the page says in its language.
    fn labelled(&mut self, what: What, label: &str, text: Option<&String>) -> Option<()> {
        if let Some(text) = text {
            let r = self.next(&format!("\n{label}: "), text, "")?;
            self.keep(what, &r);
        }
        Some(())
    }

    fn details(&mut self, i: usize, k: usize, d: &Details) -> Option<()> {
        // lang: as-is, as `captain-core` `plans/parts.rs` writes them.
        for (cell, label, text) in [
            (Cell::Does, "What it does", &d.does),
            (Cell::Pros, "For", &d.pros),
            (Cell::Cons, "Against", &d.cons),
            (Cell::Effort, "Effort", &d.effort),
            (Cell::Changes, "Subtasks", &d.changes),
        ] {
            self.labelled(What::Side(i, k, cell), label, text.as_ref())?;
        }
        Some(())
    }

    fn bold(&mut self, what: What, text: &str) -> Option<()> {
        let r = self.next("\n**", text, "**")?;
        self.keep(what, &r);
        Some(())
    }

    fn opening(&mut self, o: &Opening) -> Option<()> {
        // lang: as-is, as `captain-core` `plans/opening.rs` writes them.
        self.labelled(What::Problem, "Problem", Some(&o.problem))?;
        for (what, drawing, label, p) in [
            (What::Today, What::TodayDrawing, "Today", &o.today),
            (What::After, What::AfterDrawing, "After", &o.after),
        ] {
            if let Some(p) = p {
                self.labelled(what, label, Some(&p.text))?;
                self.fenced(drawing, p.drawing.as_deref())?;
            }
        }
        self.labelled(What::Approach, "Approach", o.approach.as_ref())?;
        if o.left_out.is_empty() {
            return Some(());
        }
        let mut from = self
            .next("\nLeft out: ", &o.left_out.join(LEFT_OUT_GAP), "")?
            .start;
        for (i, one) in o.left_out.iter().enumerate() {
            self.keep(What::LeftOut(i), &(from..from + one.len()));
            from += one.len() + LEFT_OUT_GAP.len();
        }
        Some(())
    }

    /// The code with its fence lines, so it reads as code of its language.
    fn code(&mut self, what: What, s: Option<&Snippet>) -> Option<()> {
        self.fenced(what, s.map(|s| s.code.as_str()))
    }

    fn fenced(&mut self, what: What, code: Option<&str>) -> Option<()> {
        let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
            return Some(());
        };
        let r = self.next("\n", code, "")?;
        let from = self.prose[..r.start - 1].rfind('\n').map_or(0, |i| i + 1);
        let close = self.prose.get(r.end + 1..)?;
        self.at = r.end + 1 + close.find('\n').unwrap_or(close.len());
        self.keep(what, &(from..self.at));
        Some(())
    }
}

fn find(parts: &Parts, prose: &str, base: usize) -> Option<Vec<(What, Range<usize>)>> {
    let mut f = Finder {
        prose,
        base,
        at: 0,
        out: Vec::new(),
    };
    if parts.goal.is_empty() || !prose.starts_with(&parts.goal) {
        return None;
    }
    f.keep(What::Goal, &(0..parts.goal.len()));
    f.at = parts.goal.len();
    f.labelled(What::Background, "Background", parts.background.as_ref())?;
    if !parts.facts.is_empty() {
        f.line(What::Facts, &parts.facts.join(" · "))?;
    }
    if !parts.browser_hosts.is_empty() {
        // lang: as-is, as `captain-core` `plans/parts.rs` writes it.
        let hosts = parts.browser_hosts.join(", ");
        f.labelled(What::BrowserHosts, "Sites for the browser", Some(&hosts))?;
    }
    if let Some(o) = &parts.opening {
        f.opening(o)?;
    }
    for (i, d) in parts.decisions.iter().enumerate() {
        f.labelled(What::Question(i), "To decide", d.question.as_ref())?;
        f.labelled(What::About(i), "Background", d.background.as_ref())?;
        for (k, side) in d.sides().iter().enumerate() {
            if k == 0 {
                f.bold(What::Side(i, k, Cell::Name), side.name)?;
                f.line(What::Why(i), &d.why)?;
            } else {
                let r = f.next("\nAlternative: ", side.name, "")?; // lang: as-is
                f.keep(What::Side(i, k, Cell::Name), &r);
            }
            if let Some(details) = side.details {
                f.details(i, k, details)?;
            }
            f.code(What::Side(i, k, Cell::Code), side.snippet)?;
        }
    }
    for (i, r) in parts.risks.iter().enumerate() {
        f.bold(What::Risk(i), &r.what)?;
        f.line(What::Consequence(i), &r.consequence)?;
        if let Some(g) = &r.guard {
            f.line(What::Guard(i), g)?;
        }
    }
    if let Some(n) = &parts.notes {
        let r = f.next("\n", n, "")?;
        for p in cut(&prose[r.clone()]) {
            f.keep(What::Notes, &(r.start + p.start..r.start + p.end));
        }
    }
    Some(f.out)
}

/// The added (`true`) and removed lines of a fenced block that shows a change; none in plain code,
/// where a line may start with a minus too.
#[must_use]
pub fn diff_lines(block: &str) -> Vec<(Range<usize>, bool)> {
    let mut at = 0;
    let mut lines: Vec<(Range<usize>, &str)> = Vec::new();
    for raw in block.split_inclusive('\n') {
        let line = raw.trim_end_matches('\n');
        lines.push((at..at + line.len(), line));
        at += raw.len();
    }
    let Some(inside) = lines.get(1..lines.len().saturating_sub(1)) else {
        return Vec::new();
    };
    let change = |l: &str| l.is_empty() || l.starts_with([' ', '+', '-']);
    if !inside.iter().all(|(_, l)| change(l)) {
        return Vec::new();
    }
    inside
        .iter()
        .filter(|(r, l)| r.len() > 1 && l.starts_with(['+', '-']))
        .map(|(r, l)| (r.clone(), l.starts_with('+')))
        .collect()
}

/// The page's pieces in the order of the file: the parts when the plan has them and the text still
/// says the same, else the text as it is. `folded` is left out of a plan in prose.
#[must_use]
pub fn pieces(d: &PlanData, folded: Option<&Range<usize>>) -> Vec<(What, Range<usize>)> {
    if let Some(found) = by_part(d) {
        return found;
    }
    let md = d.doc.as_ref().map_or("", |d| d.markdown.as_str());
    let all = cut(md);
    let all = match folded {
        Some(gone) => without(md, all, gone),
        None => all,
    };
    all.into_iter().map(|r| (What::Text, r)).collect()
}

/// `None` for a plan in prose.
#[must_use]
pub fn by_part(d: &PlanData) -> Option<Vec<(What, Range<usize>)>> {
    let doc = d.doc.as_ref()?;
    let parts = doc.plan.as_ref()?.parts.as_ref()?;
    let md = doc.markdown.as_str();
    let mine = spans(d, doc);
    let at = |f: Field| {
        mine.iter()
            .find(|s| s.task_id == d.root_id && s.field == f)
            .map(|s| s.range.clone())
    };
    let (title, prose) = (at(Field::Title)?, at(Field::PlanProse)?);
    let found = find(parts, md.get(prose.clone())?, prose.start)?;
    let brief = title.end..md.get(..prose.start)?.rfind("## Plan")?;
    // What the brief says to its agent only is not on the page.
    let agents = at(Field::Brief).map_or(brief.end..brief.end, |r| {
        let whole = md.get(r.clone()).unwrap_or_default();
        match captain_protocol::for_the_person(whole) {
            (persons, Some(_)) => r.start + persons.len()..r.end,
            _ => r.end..r.end,
        }
    });
    let mut out = vec![(What::Title, title)];
    for shown in [brief.start..agents.start, agents.end..brief.end] {
        out.extend(
            cut(md.get(shown.clone())?)
                .into_iter()
                .map(|r| shown.start + r.start..shown.start + r.end)
                .filter(|r| !md[r.clone()].trim().is_empty())
                .map(|r| (What::Brief, r)),
        );
    }
    out.extend(found);
    Some(out)
}

#[cfg(test)]
#[path = "parts_tests.rs"]
mod tests;
