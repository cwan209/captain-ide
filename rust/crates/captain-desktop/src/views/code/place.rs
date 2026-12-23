//! Finding a comment's lines again in a diff that has changed since: by their text, and by the
//! lines around them, since `}` or `return x` is all over a file. No GPUI here.

use serde::{Deserialize, Serialize};

use super::review::{Side, Spot};

/// How far up to look for a line that tells repeated code apart: usually its function's name.
const REACH: usize = 20;
/// How far below a line of the same block its old neighbour may be by now.
const INSERTED: usize = 5;
/// The daemon takes 4000 UTF-16 units; a UTF-8 byte is never less than one.
const MAX_BYTES: usize = 4000;

/// The lines right before and after the commented ones, without blank lines. Both are empty on a
/// comment from before protocol 1.47.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Near {
    pub prefix: String,
    pub suffix: String,
}

type Line<'a> = (u32, &'a str);

/// One side's lines in a patch: (line number, text).
fn lines(patch: &str, side: Side) -> Vec<(u32, &str)> {
    let mut at: Option<(u32, u32)> = None;
    let mut out = Vec::new();
    for l in patch.lines() {
        if let Some(header) = l.strip_prefix("@@ ") {
            at = super::editor_line::hunk_starts(header);
            continue;
        }
        let Some((old, new)) = at.as_mut() else {
            continue;
        };
        let (in_old, in_new) = match l.chars().next() {
            Some(' ') => (true, true),
            Some('-') => (true, false),
            Some('+') => (false, true),
            _ => continue,
        };
        match side {
            Side::Old if in_old => out.push((*old, &l[1..])),
            Side::New if in_new => out.push((*new, &l[1..])),
            _ => {}
        }
        *old += u32::from(in_old);
        *new += u32::from(in_new);
    }
    out
}

/// The text of the lines a comment is on, to find them again.
#[must_use]
pub fn quote(patch: &str, at: &Spot) -> String {
    lines(patch, at.side)
        .into_iter()
        .filter(|(n, _)| (at.line..=at.end_line).contains(n))
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where `want` starts in `all`, as indexes. Lines on both sides of a hunk border don't join.
fn found(all: &[Line], want: &[&str]) -> Vec<usize> {
    all.windows(want.len())
        .enumerate()
        .filter(|(_, w)| w.windows(2).all(|p| p[0].0 + 1 == p[1].0))
        .filter(|(_, w)| w.iter().zip(want).all(|((_, t), q)| t.trim_end() == *q))
        .map(|(i, _)| i)
        .collect()
}

/// The lines before index `at`, nearest first: no blank ones, and none past a hunk border.
fn above<'a>(all: &'a [Line], at: usize) -> impl Iterator<Item = &'a str> {
    (1..=at)
        .rev()
        .take_while(|&i| all.get(i).is_none_or(|l| all[i - 1].0 + 1 == l.0))
        .map(|i| all[i - 1].1.trim_end())
        .filter(|t| !t.is_empty())
}

/// The first line from index `at` on that is not blank, in the same hunk as the one before `at`.
fn below<'a>(all: &'a [Line], at: usize) -> Option<&'a str> {
    (at..all.len())
        .take_while(|&i| i > 0 && all[i - 1].0 + 1 == all[i].0)
        .map(|i| all[i].1.trim_end())
        .find(|t| !t.is_empty())
}

/// Whether the lines before index `at` are `prefix`.
fn follows(all: &[Line], at: usize, prefix: &str) -> bool {
    let mut up = above(all, at);
    prefix.lines().rev().all(|l| up.next() == Some(l))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Whether index `at` is still in the block that starts with the line `head`, or not far below
/// `head` where that is only the line before.
fn under(all: &[Line], at: usize, head: &str) -> bool {
    let Some(deep) = all.get(at).map(|(_, t)| indent(t)) else {
        return false;
    };
    for (n, l) in above(all, at).enumerate() {
        if l == head {
            return indent(head) < deep || n < INSERTED;
        }
        if indent(l) < deep && indent(l) <= indent(head) {
            return false;
        }
    }
    false
}

/// What to keep with a comment so its lines are not taken for others with the same text: the
/// lines above, up to one that is in the diff only once (usually the function's name), and the
/// line below. Of repeated text the line below is left out, as it proves nothing: once a function
/// is deleted, its twin above has the same lines after it.
#[must_use]
pub fn near(patch: &str, at: &Spot, quote: &str) -> Near {
    let all = lines(patch, at.side);
    let want: Vec<&str> = quote.split('\n').map(str::trim_end).collect();
    let same = found(&all, &want);
    let Some(&here) = same.iter().find(|&&i| all[i].0 == at.line) else {
        return Near::default();
    };
    let suffix = below(&all, here + want.len())
        .filter(|t| t.len() <= MAX_BYTES)
        .unwrap_or_default();
    let mut prefix = String::new();
    for l in above(&all, here).take(REACH) {
        if prefix.len() + l.len() >= MAX_BYTES {
            break;
        }
        prefix = if prefix.is_empty() {
            l.to_owned()
        } else {
            format!("{l}\n{prefix}")
        };
        if all.iter().filter(|(_, t)| t.trim_end() == l).count() < 2 {
            break;
        }
    }
    let suffix = if same.len() > 1 && !prefix.is_empty() {
        String::new()
    } else {
        suffix.to_owned()
    };
    Near { prefix, suffix }
}

/// The last of the commented lines as the diff numbers them now: the same text on the same side
/// and in the same surroundings, nearest to where it was. `None` when the agent changed those
/// lines or the diff no longer shows them.
#[must_use]
pub fn place(patch: &str, at: &Spot, quote: &str, near: &Near) -> Option<u32> {
    let all = lines(patch, at.side);
    // Not `lines()`: a commented empty line is one line of text, not none.
    let want: Vec<&str> = quote.split('\n').map(str::trim_end).collect();
    let (prefix, suffix) = (near.prefix.as_str(), near.suffix.as_str());
    let head = prefix.lines().next().unwrap_or_default();
    let there = |line: &str| !line.is_empty() && all.iter().any(|(_, t)| t.trim_end() == line);
    let (head_there, suffix_there) = (there(head), there(suffix));
    let fits = |i: usize| {
        if prefix.is_empty() && suffix.is_empty() {
            return true;
        }
        if !prefix.is_empty() && (follows(&all, i, prefix) || under(&all, i, head)) {
            return true;
        }
        // Not where it was below its old neighbour, so that one must be gone or no block's start.
        let free = !head_there || indent(head) >= all.get(i).map_or(0, |(_, t)| indent(t));
        let next = below(&all, i + want.len()) == Some(suffix);
        free && !suffix.is_empty() && (next || !suffix_there)
    };
    found(&all, &want)
        .into_iter()
        .filter(|&i| fits(i))
        // Where the lines around are all as they were, before a place with only some of them.
        .map(|i| {
            let next = suffix.is_empty() || below(&all, i + want.len()) == Some(suffix);
            (!follows(&all, i, prefix), !next, all[i].0)
        })
        .min_by_key(|&(above, below, n)| (above, below, n.abs_diff(at.line)))
        .map(|(.., n)| n)
        .map(|first| first + u32::try_from(want.len() - 1).unwrap_or(0))
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
