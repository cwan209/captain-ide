//! A plan handed in by parts (protocol 1.44): the goal, each decision with its reason and the other
//! choice, each risk. The page gives every part its own look (Luke 12/22: "主次不分，字体都一样"). // lang: as-is
//! PLAN.md holds the parts word for word, so each is found there and comments anchor as in prose.

use std::ops::Range;

use serde::Deserialize;

use super::anchor::spans;
use super::data::{Field, PlanData};
use super::pieces::{cut, without};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Snippet {
    pub path: Option<String>,
    pub code: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Decision {
    pub choice: String,
    pub why: String,
    pub alternative: Option<String>,
    pub snippet: Option<Snippet>,
    pub alternative_snippet: Option<Snippet>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Risk {
    pub what: String,
    pub consequence: String,
    pub guard: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Parts {
    pub goal: String,
    pub facts: Vec<String>,
    pub decisions: Vec<Decision>,
    pub risks: Vec<Risk>,
    pub notes: Option<String>,
}

/// What a piece of the text is; the number says of which decision or risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Prose, in the order of the file.
    Text,
    Title,
    Goal,
    Facts,
    Choice(usize),
    Why(usize),
    Code(usize),
    Alternative(usize),
    OtherCode(usize),
    Risk(usize),
    Consequence(usize),
    Guard(usize),
    Notes,
    /// The task's own brief and done-when.
    Brief,
}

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

    fn bold(&mut self, what: What, text: &str) -> Option<()> {
        let r = self.next("\n**", text, "**")?;
        self.keep(what, &r);
        Some(())
    }

    /// The code with its fence lines, so it reads as code of its language.
    fn code(&mut self, what: What, s: Option<&Snippet>) -> Option<()> {
        let Some(s) = s.filter(|s| !s.code.trim().is_empty()) else {
            return Some(());
        };
        let r = self.next("\n", &s.code, "")?;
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
    if !parts.facts.is_empty() {
        f.line(What::Facts, &parts.facts.join(" · "))?;
    }
    for (i, d) in parts.decisions.iter().enumerate() {
        f.bold(What::Choice(i), &d.choice)?;
        f.line(What::Why(i), &d.why)?;
        f.code(What::Code(i), d.snippet.as_ref())?;
        if let Some(a) = &d.alternative {
            let r = f.next("\nAlternative: ", a, "")?; // lang: as-is
            f.keep(What::Alternative(i), &r);
        }
        f.code(What::OtherCode(i), d.alternative_snippet.as_ref())?;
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
    let mut out = vec![(What::Title, title)];
    out.extend(
        cut(md.get(brief.clone())?)
            .into_iter()
            .map(|r| brief.start + r.start..brief.start + r.end)
            .filter(|r| !md[r.clone()].trim().is_empty())
            .map(|r| (What::Brief, r)),
    );
    out.extend(found);
    Some(out)
}

#[cfg(test)]
#[path = "parts_tests.rs"]
mod tests;
