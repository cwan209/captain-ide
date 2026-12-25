//! Where comments sit in PLAN.md as the page renders it. gpui-kit's Markdown view maps a selection
//! back to a byte range of the source; this turns that range into what `comment.add` takes (task,
//! field, quote, context), and a thread's anchor back into a source range to highlight. Unlike the
//! TUI, which quotes whole lines, a selection here quotes exactly the words picked.
//!
//! PLAN.md copies each commentable field verbatim from (`line`, `col`) of its section (core
//! `plans::plan_markdown`). Anchors and `col` count UTF-16 units, as core does (TS parity); ranges
//! here are bytes of the Markdown source.

use std::ops::Range;

use serde::Deserialize;
use serde_json::{Value, json};

use super::data::{Field, PlanData, PlanDoc, Thread};
use super::mockup::Spot;

/// Same as core's anchor context: enough to tell repeats apart.
const CONTEXT_UNITS: usize = 32;

/// The current text of a field PLAN.md copies verbatim (core `plans::plan_markdown`).
#[must_use]
pub fn field_text(d: &PlanData, doc: &PlanDoc, task: &str, field: Field) -> Option<String> {
    let t = |s: &str| s.trim_end_matches('\n').to_owned();
    match field {
        Field::PlanProse => Some(t(doc.prose())),
        Field::Node | Field::Mockup => None,
        Field::Title => d.node(task).map(|n| n.title.clone()),
        Field::Brief => d.node(task).map(|n| t(&n.brief)),
        Field::Acceptance => d.node(task).map(|n| t(&n.acceptance)),
    }
}

/// One field's place in the Markdown source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub task_id: String,
    pub field: Field,
    pub range: Range<usize>,
}

/// Byte offset of UTF-16 unit `units` into `s`, or `None` when it falls inside a character or
/// past the end.
fn byte_at(s: &str, units: usize) -> Option<usize> {
    let mut seen = 0;
    for (b, c) in s.char_indices() {
        if seen == units {
            return Some(b);
        }
        seen += c.len_utf16();
    }
    (seen == units).then_some(s.len())
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Every commentable field and where it sits now. A section whose text is not where the doc says
/// (tree and doc read at different moments) is left out until both agree again.
#[must_use]
pub fn spans(d: &PlanData, doc: &PlanDoc) -> Vec<Span> {
    let md = doc.markdown.as_str();
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(md.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    doc.sections
        .iter()
        .filter_map(|s| {
            let text = field_text(d, doc, &s.task_id, s.field)?;
            let line = *line_starts.get(s.line)?;
            let start = line + byte_at(md.get(line..)?, s.col)?;
            let end = start + text.len();
            (md.get(start..end)? == text).then(|| Span {
                task_id: s.task_id.clone(),
                field: s.field,
                range: start..end,
            })
        })
        .collect()
}

/// What `comment.add` takes for a selection.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub task_id: String,
    pub field: Field,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    /// Where on the mockup; `quote` is then the element's own text.
    #[serde(default)]
    pub spot: Option<Spot>,
}

impl Quote {
    #[must_use]
    pub fn params(&self, body: &str) -> Value {
        let mut p = json!({
            "taskId": self.task_id,
            "field": self.field.as_str(),
            "quote": self.quote,
            "prefix": self.prefix,
            "suffix": self.suffix,
            "body": body.trim(),
        });
        if let Some(spot) = &self.spot {
            p["spot"] = json!(spot);
        }
        p
    }
}

/// The quote for source bytes `sel`: cut to one field (a quote never spans two), the one most of the
/// selection is in. The first one was taken before, so a comment on the whole plan went out as one on
/// its title (exploratory test 12/23). Surrounding whitespace dropped so a sloppy drag still anchors on words.
/// `None` when it starts outside every field (headings PLAN.md adds, task facts) or is blank.
#[must_use]
pub fn quote_at(d: &PlanData, doc: &PlanDoc, sel: Range<usize>) -> Option<Quote> {
    let all = spans(d, doc);
    let shared = |s: &Span| {
        let (from, to) = (sel.start.max(s.range.start), sel.end.min(s.range.end));
        to.saturating_sub(from)
    };
    let most = all.iter().map(shared).max().filter(|n| *n > 0)?;
    let span = all.iter().find(|s| shared(s) == most)?;
    let text = doc.markdown.get(span.range.clone())?;
    let from = sel.start.max(span.range.start) - span.range.start;
    let to = sel.end.min(span.range.end) - span.range.start;
    quote_in(&span.task_id, span.field, text, from..to)
}

/// The quote for the bytes `sel` of `text`, all of the field of that task. `None` when they are blank.
#[must_use]
pub fn quote_in(task: &str, field: Field, text: &str, sel: Range<usize>) -> Option<Quote> {
    let raw = text.get(sel.clone())?;
    let quote = raw.trim();
    if quote.is_empty() {
        return None;
    }
    let start = sel.start + (raw.len() - raw.trim_start().len());
    let end = start + quote.len();
    let before: Vec<u16> = text[..start].encode_utf16().collect();
    let after: Vec<u16> = text[end..].encode_utf16().collect();
    Some(Quote {
        task_id: task.to_owned(),
        field,
        quote: quote.to_owned(),
        prefix: String::from_utf16_lossy(&before[before.len().saturating_sub(CONTEXT_UNITS)..]),
        suffix: String::from_utf16_lossy(&after[..CONTEXT_UNITS.min(after.len())]),
        spot: None,
    })
}

/// Source bytes a thread is on now: its anchor in its field, or its task's title for a comment on
/// the whole node. `None` for an orphaned thread, or one whose anchor no longer fits its field.
#[must_use]
pub fn thread_range(spans: &[Span], doc: &PlanDoc, t: &Thread) -> Option<Range<usize>> {
    if t.state == "orphaned" {
        return None;
    }
    let field = if t.field == Field::Node {
        Field::Title
    } else {
        t.field
    };
    let span = spans
        .iter()
        .find(|s| s.task_id == t.task_id && s.field == field)?;
    if t.field == Field::Node {
        return Some(span.range.clone());
    }
    let a = t.anchor?;
    let text = doc.markdown.get(span.range.clone())?;
    if a.end < a.start || a.end > units(text) {
        return None;
    }
    Some(span.range.start + byte_at(text, a.start)?..span.range.start + byte_at(text, a.end)?)
}

/// Ranges to highlight: open threads only, in source order (resolved ones are not marked in text).
#[must_use]
pub fn highlights(d: &PlanData, doc: &PlanDoc) -> Vec<(String, Range<usize>)> {
    let all = spans(d, doc);
    let mut out: Vec<(String, Range<usize>)> = d
        .threads
        .iter()
        .filter(|t| t.state == "open")
        .filter_map(|t| Some((t.id.clone(), thread_range(&all, doc, t)?)))
        .collect();
    out.sort_by_key(|(_, r)| r.start);
    out
}

#[cfg(test)]
#[path = "anchor_tests.rs"]
mod tests;
