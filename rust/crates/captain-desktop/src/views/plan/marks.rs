//! Where a plan changed after the person read it: which decision, risk, piece of text or task is new
//! or says something else, and what it said before. The bar tells it in a few words (`facts.rs`);
//! the page marks each place (Luke 12/24: no red and green in a plan).

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::anchor::spans;
use super::changed::{Change, Kind, Mark, diff};
use super::data::{Field, PlanData};
use super::parts::{Cell, What, pieces};
use super::plain;
use crate::{t, tf};

/// A plan of more blocks than this where none stands as it was is another plan: marks on
/// everything would say nothing.
const FEW: usize = 3;

/// A part of the page that is marked as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Place {
    Goal,
    Opening,
    Decision(usize),
    Risk(usize),
    /// A piece of prose, known by its words: its number changes when the brief is folded.
    Text(String),
    Task(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub place: Place,
    pub new: bool,
    /// The words that are gone from here. Empty when there are only more of them.
    pub was: Vec<String>,
}

/// One place of the plan as it stood.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    place: Place,
    /// Whole lines of the file, less the drawings.
    text: String,
    drawings: String,
    /// Of the options, folded on the page: its lines alone say nothing.
    #[serde(default)]
    code: String,
    /// What it is known by, the surest first.
    keys: Vec<String>,
}

impl Block {
    fn lines(&self) -> Vec<String> {
        let lines = plain::lines(&self.text, true);
        lines.into_iter().map(|(_, l)| l).collect()
    }

    fn same(&self, o: &Self) -> bool {
        self.text == o.text && self.drawings == o.drawings && self.code == o.code
    }

    /// The option the plan goes with.
    fn choice(&self) -> Option<&String> {
        let last = matches!(self.place, Place::Decision(_)).then(|| self.keys.get(1));
        last.flatten()
    }
}

fn kind(p: &Place) -> std::mem::Discriminant<Place> {
    std::mem::discriminant(p)
}

/// The places of the plan's own text; its tasks are compared by id (`changed.rs`).
#[must_use]
pub fn blocks(d: &PlanData) -> Vec<Block> {
    let Some(doc) = &d.doc else { return Vec::new() };
    let md = doc.markdown.as_str();
    let mine = spans(d, doc);
    let prose = mine
        .iter()
        .find(|s| s.task_id == d.root_id && s.field == Field::PlanProse);
    let Some(prose) = prose.map(|s| s.range.clone()) else {
        return Vec::new();
    };
    let mut out: Vec<Block> = Vec::new();
    let mut copied = 0;
    for (what, r) in pieces(d, None) {
        let words = md.get(r.clone()).unwrap_or_default().trim();
        if r.start >= prose.end || r.end <= prose.start || words.is_empty() {
            continue;
        }
        let place = match what {
            What::Title | What::Brief => continue,
            What::Goal | What::Background | What::Facts | What::BrowserHosts | What::Problem => {
                Place::Goal
            }
            What::Today
            | What::TodayDrawing
            | What::After
            | What::AfterDrawing
            | What::Approach
            | What::LeftOut(_) => Place::Opening,
            What::Question(i) | What::About(i) | What::Why(i) | What::Side(i, ..) => {
                Place::Decision(i)
            }
            What::Risk(i) | What::Consequence(i) | What::Guard(i) => Place::Risk(i),
            What::Text | What::Notes => Place::Text(words.to_owned()),
        };
        if out.last().is_none_or(|b| b.place != place) {
            out.push(Block {
                keys: match what {
                    What::Side(.., Cell::Name) => Vec::new(),
                    _ => vec![words.lines().next().unwrap_or_default().to_owned()],
                },
                place,
                text: String::new(),
                drawings: String::new(),
                code: String::new(),
            });
        }
        let Some(b) = out.last_mut() else { continue };
        if matches!(what, What::TodayDrawing | What::AfterDrawing) {
            b.drawings.push_str(words);
            continue;
        }
        if matches!(what, What::Side(.., Cell::Code)) {
            b.code.push_str(words);
            continue;
        }
        if let What::Side(.., Cell::Name) = what {
            // A decision without a question is known by its choice.
            if b.keys.is_empty() {
                b.keys.push(words.to_owned());
            }
            b.keys.push(words.to_owned());
        }
        // Several pieces may stand on one line, as the things left out do.
        let line = whole_lines(md, &r);
        if line.start < copied {
            continue;
        }
        copied = line.end;
        b.text.push_str(md.get(line).unwrap_or_default());
        b.text.push('\n');
    }
    out
}

/// With the label in front, which says what the words are.
fn whole_lines(md: &str, r: &Range<usize>) -> Range<usize> {
    let from = md[..r.start].rfind('\n').map_or(0, |i| i + 1);
    let to = md[r.end..].find('\n').map_or(md.len(), |i| r.end + i);
    from..to
}

/// The places that are new or changed. `changes`: what someone else than the person changed.
#[must_use]
pub fn spots(was: &[Block], now: &[Block], changes: &[Change]) -> Vec<Spot> {
    let mut out = Vec::new();
    if changes.iter().any(|c| c.kind == Kind::Text) {
        out.extend(texts(was, now));
    }
    out.extend(changes.iter().filter_map(|c| {
        let now = c.lines.iter().filter(|(m, _)| *m == Mark::Added);
        let now: Vec<&str> = now.map(|(_, l)| l.as_str()).collect();
        let now = now.join("\n");
        let gone = c.lines.iter().filter_map(|(m, l)| match m {
            Mark::Added => None,
            Mark::Removed => sentences_gone(l, &now),
            Mark::Note => Some(l.clone()),
        });
        Some(Spot {
            place: Place::Task(c.task.clone()?),
            new: c.kind == Kind::Added,
            was: gone.collect(),
        })
    }));
    out
}

fn texts(was: &[Block], now: &[Block]) -> Vec<Spot> {
    if was.is_empty() {
        return Vec::new();
    }
    let mut old: Vec<&Block> = was.iter().collect();
    let mut left: Vec<&Block> = Vec::new();
    for n in now {
        match old
            .iter()
            .position(|o| kind(&o.place) == kind(&n.place) && o.same(n))
        {
            Some(i) => drop(old.remove(i)),
            None => left.push(n),
        }
    }
    if left.len() == now.len() && now.len() > FEW {
        return Vec::new();
    }
    let mut pairs: Vec<(&Block, Option<&Block>)> = left.iter().map(|n| (*n, None)).collect();
    let alike: [fn(&Block, &Block) -> bool; 3] = [
        |a, b| matches!(a.place, Place::Goal | Place::Opening) || a.keys.first() == b.keys.first(),
        |a, b| a.keys.iter().any(|k| b.keys.contains(k)),
        |_, _| true,
    ];
    for (pass, like) in alike.into_iter().enumerate() {
        for at in 0..pairs.len() {
            let (n, None) = pairs[at] else { continue };
            // Written anew, one can only be the other when there is no other.
            let lone = |mut of: Vec<&Block>| {
                of.retain(|b| kind(&b.place) == kind(&n.place));
                of.len() == 1
            };
            let open = pairs.iter().filter(|(_, o)| o.is_none()).map(|(n, _)| *n);
            if pass == 2 && !(lone(old.clone()) && lone(open.collect())) {
                continue;
            }
            let found = old
                .iter()
                .position(|o| kind(&o.place) == kind(&n.place) && like(o, n));
            pairs[at].1 = found.map(|i| old.remove(i));
        }
    }
    if left.len() == now.len() && pairs.iter().all(|(_, o)| o.is_none()) {
        return Vec::new();
    }
    pairs
        .into_iter()
        .map(|(n, o)| Spot {
            place: n.place.clone(),
            new: o.is_none(),
            was: o.map_or_else(Vec::new, |o| gone(o, n)),
        })
        .collect()
}

/// The plan went from one of its options to another that both versions could name. Else its option
/// reads otherwise now or is a new one, which no comparison of words can tell apart: "the choice
/// was" stood over one that was only reworded (real leader, 12/24). Every option, the choice first.
#[must_use]
pub fn switched(old: &[&str], new: &[&str]) -> bool {
    match (old.first(), new.first()) {
        (Some(was), Some(is)) => was != is && (new.contains(was) || old.contains(is)),
        _ => false,
    }
}

/// Without the number of a list: one put in above moved them all on.
fn unnumbered(s: &str) -> &str {
    let rest = s.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.strip_prefix(". ").filter(|_| rest.len() < s.len());
    rest.unwrap_or(s)
}

/// The sentences of `line` that `now` does not have, with "…" for the others. `None` when it has
/// them all: something was only added.
fn sentences_gone(line: &str, now: &str) -> Option<String> {
    let label = plain::label(line);
    let mut out = String::new();
    let mut left_out = false;
    for s in line[label.len()..].split_inclusive(['。', '；', '！', '？', '·']) {
        if now.contains(unnumbered(s.trim_matches([' ', '。', '；', '·']))) {
            left_out = true;
            continue;
        }
        if std::mem::take(&mut left_out) {
            out.push('…');
        }
        out.push_str(s);
    }
    let end = if left_out { "…" } else { "" };
    (!out.is_empty()).then(|| format!("{label}{out}{end}"))
}

/// What `o` said that `n` does not. Words that only stand elsewhere in it are not gone.
fn gone(o: &Block, n: &Block) -> Vec<String> {
    let lines = n.lines();
    let text = lines.join("\n");
    let now: HashSet<String> = lines.into_iter().collect();
    let turned = o.choice().filter(|c| Some(*c) != n.choice());
    // An option that is now the choice, or the other way round, is still there.
    let named = |l: &str| n.keys.iter().skip(1).any(|k| l.ends_with(k.as_str()));
    let options = |b: &Block| -> Vec<String> { b.keys.iter().skip(1).cloned().collect() };
    let (old, new) = (options(o), options(n));
    let switched = switched(
        &old.iter().map(String::as_str).collect::<Vec<_>>(),
        &new.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut out: Vec<String> = turned
        .map(|c| {
            if switched {
                tf!("原来选的是「{c}」", "It was “{c}”")
            } else {
                tf!("这里原来写的是「{c}」", "It read “{c}” here")
            }
        })
        .into_iter()
        .collect();
    out.extend(
        diff(&o.text, &n.text, true)
            .into_iter()
            // The choice was named just now.
            .filter(|(_, l)| turned != Some(l))
            .filter(|(m, l)| *m == Mark::Removed && !now.contains(l) && !named(l))
            .filter_map(|(_, l)| sentences_gone(&l, &text)),
    );
    if o.drawings != n.drawings && !o.drawings.is_empty() {
        out.push(t!("图和原来不一样", "The drawing was another one").to_owned());
    }
    if o.code != n.code && !o.code.is_empty() {
        out.push(
            t!(
                "「看代码的区别」里的代码和原来不一样",
                "The code of the options was other code"
            )
            .to_owned(),
        );
    }
    out
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod tests;
