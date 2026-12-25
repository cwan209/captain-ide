//! A failed check as a card reads it (Luke 12/22: "Long and not formatted", 18 lines in one
//! paragraph): what does not hold in a line or two, one line per criterion, and the evidence
//! folded. The verifier writes `- [pass|fail|unchecked] …` lines since then (daemon
//! `verify/service/findings.rs`, keep the two in step); an older paragraph is cut into its first
//! sentence and, folded, one sentence a line.

use super::card::Kind;
use crate::{t, tf};

/// The answer that takes the result as it is (`verify/service/answers.rs`).
pub const ACCEPT: &str = "Accept as is";

/// Before what the worker said when it stopped instead of mending it (daemon
/// `scheduler/still_failing.rs`).
const STOPPED: &str =
    "Its worker was told and stopped without handing it over again. Its last words:";
const NOT_LOOKED_AT: &str = "Nothing was checked: ";
const ONLY: &str = ". Only ";
const FAILED_CHECK: &str = "(failed check ";
const NOT_CONVERGING: &str = "; fixes are not converging";
const COMMAND_FAILED: &str = "` failed:\n";
/// Lines of a failed command's output that the card shows.
const LAST_LINES: usize = 3;

/// Columns the lead and a criterion may take before they are cut (a CJK character is two).
const LEAD: usize = 180;
/// Verifiers say what they saw first and what is missing last, so a short cut hid just that
/// (real Claude, 12/23): only an endless one is cut.
const CHECK: usize = 400;
/// One that holds needs no more than its name; verifiers explain it at length all the same.
const HOLDS: usize = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Fail,
    Unchecked,
    Pass,
}

impl Mark {
    /// Its sign before the line, and the word a screen reader and a test read.
    #[must_use]
    pub fn sign(self) -> (&'static str, &'static str) {
        match self {
            Self::Fail => ("✗", t!("没过", "Failed")),
            Self::Unchecked => ("?", t!("没查成", "Not checked")),
            Self::Pass => ("✓", t!("通过", "Holds")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub mark: Mark,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Nothing failed: some criteria could only not be checked.
    pub unsure: bool,
    /// Nobody looked at the work: there is no result to take.
    pub unread: bool,
    /// What does not hold.
    pub lead: String,
    /// The score, when no line per criterion says it already.
    pub score: Option<String>,
    /// Failures first, then what could not be checked, then what holds.
    pub checks: Vec<Check>,
    /// The rest, shown on a click; empty when the card already says all.
    pub details: String,
}

impl Report {
    /// What the check came to. Nothing failed where criteria could only not be checked.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match (self.unread, self.unsure) {
            (true, _) => t!("没法验收", "Couldn't check"),
            (_, true) => t!("没法全部验收", "Couldn't check everything"),
            _ => Kind::VerifyFail.label(),
        }
    }
}

/// Reads a `verify_fail` ask's body.
#[must_use]
pub fn read(body: &str) -> Report {
    if let Some(rest) = body.strip_prefix("Verifiers disagree on \"") {
        return disagree(rest);
    }
    let (head, text) = match body.split_once('\n') {
        Some((h, rest)) if h.starts_with("Verification of \"") && h.ends_with(':') => (h, rest),
        _ => ("", body),
    };
    // After the title, which may hold brackets of its own.
    let after = head.rsplit_once('"').map_or("", |(_, r)| r);
    let score = score_in(after);
    let (text, stopped) = match text.rsplit_once(STOPPED) {
        Some((found, last)) => (found, Some(last.trim())),
        None => (text, None),
    };
    let text = text.trim();
    if let Some(mut r) = other_branch(text) {
        add_stopped(&mut r, stopped);
        return r;
    }
    let mut r = command(text)
        .or_else(|| structured(text))
        .unwrap_or_else(|| paragraph(text));
    let count = |m| r.checks.iter().filter(|c| c.mark == m).count();
    let unchecked = count(Mark::Unchecked);
    // As strict as the daemon's `nothing_failed`: what no line accounts for may have failed.
    r.unsure = after.trim_start().starts_with("partial")
        && unchecked > 0
        && count(Mark::Fail) == 0
        && !text.contains("Goal not reached")
        && score.is_some_and(|(p, n)| p + unchecked == n);
    if score == Some((count(Mark::Pass), r.checks.len())) && !text.contains("Goal not reached") {
        tally(&mut r);
    }
    r.score = score
        .filter(|_| r.checks.is_empty())
        .map(|(p, n)| tf!("{n} 条完成条件里 {p} 条通过。", "{p} of {n} criteria hold."));
    if let Some(n) = given_up(after) {
        let line = tf!(
            "已经 {n} 次没过，agent 停下来等你决定。",
            "It failed {n} times; the agent stopped and waits for you."
        );
        let lead = format!("{}\n{line}", r.lead);
        lead.trim().clone_into(&mut r.lead);
    }
    add_stopped(&mut r, stopped);
    r
}

/// How often the check failed, when the daemon stopped the worker for it (`verify/service/judge.rs`).
fn given_up(after_title: &str) -> Option<usize> {
    let (n, _) = after_title
        .split_once(FAILED_CHECK)?
        .1
        .split_once(NOT_CONVERGING)?;
    n.parse().ok()
}

/// A check command of the repository that failed (`verify/service.rs`). The card ended with
/// "failed:" and nothing after it: what the command printed last is what says why.
fn command(text: &str) -> Option<Report> {
    let (command, output) = text.strip_prefix('`')?.split_once(COMMAND_FAILED)?;
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // The exit code says something only when nothing else does.
    let said = match lines.split_last() {
        Some((last, rest)) if last.starts_with("(exit code ") && !rest.is_empty() => rest,
        _ => &lines[..],
    };
    let code = |l: &str| format!("`{}`", clip(&l.replace('`', "'"), LEAD).0);
    let last: Vec<String> = said[said.len().saturating_sub(LAST_LINES)..]
        .iter()
        .map(|l| code(l))
        .collect();
    let command = code(&command.split_whitespace().collect::<Vec<_>>().join(" "));
    let lead = if last.is_empty() {
        tf!("检查命令 {command} 没过。", "The check {command} failed.")
    } else {
        tf!(
            "检查命令 {command} 没过，最后输出：\n{}",
            "The check {command} failed. It printed last:\n{}",
            last.join("\n")
        )
    };
    Some(Report {
        lead,
        details: text.to_owned(),
        ..Report::default()
    })
}

/// Why the card is there: behind the click, a worker's question went unseen.
fn add_stopped(r: &mut Report, last: Option<&str>) {
    let Some(last) = last else { return };
    let (short, cut) = clip(&last.split_whitespace().collect::<Vec<_>>().join(" "), LEAD);
    let line = if short.is_empty() {
        t!(
            "执行者没有改好就停了。",
            "Its worker stopped without fixing it."
        )
        .to_owned()
    } else {
        tf!(
            "执行者没有改好就停了，它最后说：{short}",
            "Its worker stopped without fixing it. It last said: {short}"
        )
    };
    let lead = format!("{}\n{line}", r.lead);
    lead.trim().clone_into(&mut r.lead);
    if cut {
        let details = format!("{}\n\n{last}", r.details);
        details.trim().clone_into(&mut r.details);
    }
}

/// The daemon's own verdict when the task's folder shows another branch (`verify/service/off_branch.rs`).
/// The reason comes after a long path, so cutting it like a verifier's text hid it.
fn other_branch(text: &str) -> Option<Report> {
    let why = text.strip_prefix(NOT_LOOKED_AT)?.split_once(ONLY)?.0;
    let why = super::daemon_text::stray(why)?;
    Some(Report {
        lead: tf!(
            "没有验收：{why}\n只有任务自己分支上的代码会交付。把这个任务的改动放到那条分支上，再重新验收。",
            "Not checked. {why}\nOnly the code on the task's own branch is delivered. Put this task's changes there, then verify again."
        ),
        details: text.to_owned(),
        unread: true,
        ..Report::default()
    })
}

/// Whether the ask is about work nobody looked at.
#[must_use]
pub fn unread(body: &str) -> bool {
    body.split_once('\n')
        .is_some_and(|(_, t)| t.trim_start().starts_with(NOT_LOOKED_AT))
}

/// Counts instead of the verifier's own sentence, when the lines account for the whole score: it
/// gave the reason its line gives again, or said "no test passes" for one that failed (real
/// Claude, Mac mini 12/22). The sentence stays with the evidence.
fn tally(r: &mut Report) {
    let count = |m| r.checks.iter().filter(|c| c.mark == m).count();
    let (n, failed, unchecked) = (r.checks.len(), count(Mark::Fail), count(Mark::Unchecked));
    let lead = match (failed, unchecked) {
        (0, 0) => return,
        (0, u) => tf!(
            "{n} 条里有 {u} 条没查成。",
            "{u} of {n} criteria could not be checked."
        ),
        (f, 0) => tf!("{n} 条里有 {f} 条没过。", "{f} of {n} criteria failed."),
        (f, u) => tf!(
            "{n} 条里有 {f} 条没过，{u} 条没查成。",
            "{f} of {n} criteria failed, {u} could not be checked."
        ),
    };
    let said = std::mem::replace(&mut r.lead, lead);
    // A cut text is there whole already.
    if !said.is_empty() && !r.details.contains(said.trim_end_matches('…')) {
        r.details = if r.details.is_empty() {
            said
        } else {
            format!("{said}\n\n{}", r.details)
        };
    }
}

/// `(2/3)`, the first in `s`.
fn score_in(s: &str) -> Option<(usize, usize)> {
    s.split('(').skip(1).find_map(|p| {
        let (a, b) = p.split_once(')')?.0.split_once('/')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    })
}

/// `- [fail] text`; also without the dash, in capitals or bold, as models vary.
pub(in crate::views) fn check_line(line: &str) -> Option<Check> {
    let l = line.trim_start().trim_start_matches(['-', '*', ' ']);
    let (word, rest) = l.strip_prefix('[')?.split_once(']')?;
    let mark = match word.to_ascii_lowercase().as_str() {
        "fail" => Mark::Fail,
        "unchecked" => Mark::Unchecked,
        "pass" => Mark::Pass,
        _ => return None,
    };
    let text = rest.trim_start_matches(['*', ':', ' ']).trim().to_owned();
    Some(Check { mark, text })
}

fn structured(text: &str) -> Option<Report> {
    let (mut lead, mut checks, mut details) = (Vec::new(), Vec::<Check>::new(), Vec::new());
    for line in text.lines() {
        if let Some(c) = check_line(line).filter(|_| details.is_empty()) {
            checks.push(c);
        } else if checks.is_empty() {
            lead.push(line.trim());
        } else if let Some(c) = checks
            .last_mut()
            .filter(|_| details.is_empty() && line.starts_with(' ') && !line.trim().is_empty())
        {
            // The rest of a criterion that wraps.
            c.text = format!("{} {}", c.text, line.trim());
        } else {
            details.push(line);
        }
    }
    if checks.is_empty() {
        return None;
    }
    let lead = lead.join(" ").trim().to_owned();
    let (short, mut cut) = clip(&lead, LEAD);
    for c in &mut checks {
        let (text, was_cut) = clip(&c.text, if c.mark == Mark::Pass { HOLDS } else { CHECK });
        c.text = text;
        cut |= was_cut;
    }
    checks.sort_by_key(|c| c.mark);
    let details = details.join("\n");
    let details = details.trim();
    Some(Report {
        lead: short,
        checks,
        // Something is cut above: the whole text is behind the click.
        details: if cut {
            text.to_owned()
        } else {
            details
                .strip_prefix("Details:")
                .unwrap_or(details)
                .trim()
                .to_owned()
        },
        ..Report::default()
    })
}

fn paragraph(text: &str) -> Report {
    let sentences = sentences(text);
    let (lead, cut) = clip(sentences.first().map_or("", String::as_str), LEAD);
    Report {
        lead,
        details: if cut || sentences.len() > 1 {
            sentences.join("\n")
        } else {
            String::new()
        },
        ..Report::default()
    }
}

/// `- <model>: <result> <score>: <summary>` for each verifier.
fn disagree(rest: &str) -> Report {
    let text = rest.split_once('\n').map_or("", |(_, t)| t);
    let text = text.rsplit_once("\nDecide: ").map_or(text, |(t, _)| t);
    let mut checks: Vec<Check> = text
        .lines()
        .filter_map(|l| {
            let (model, said) = l.strip_prefix("- ")?.split_once(": ")?;
            let head = said.split_once(": ").map_or(said, |(h, _)| h);
            let mark = match head.split(' ').next()? {
                "pass" => Mark::Pass,
                "partial" | "fail" => Mark::Fail,
                _ => return None,
            };
            let text = format!("{model} {}", head.split_once(' ').map_or("", |(_, s)| s));
            Some(Check {
                mark,
                text: text.trim_end().to_owned(),
            })
        })
        .collect();
    checks.sort_by_key(|c| c.mark);
    Report {
        lead: t!("几个验收者的结论不一样。", "The verifiers disagree.").into(),
        checks,
        details: text.trim().to_owned(),
        ..Report::default()
    }
}

/// `text` within `max` columns, cut at a space when there is one; whether it was cut.
#[must_use]
pub fn clip(text: &str, max: usize) -> (String, bool) {
    let mut width = 0;
    let end = text.char_indices().find_map(|(i, c)| {
        width += if c.is_ascii() { 1 } else { 2 };
        (width > max).then_some(i)
    });
    let Some(end) = end else {
        return (text.to_owned(), false);
    };
    let head = &text[..end];
    let head = match head.rfind(' ') {
        Some(at) if at * 3 > end * 2 => &head[..at],
        _ => head,
    };
    // Not inside a bracket that never closes: a list of files is evidence.
    let head = match head.rfind(" (") {
        Some(at) if at * 2 > end && !head[at..].contains(')') => &head[..at],
        _ => head,
    };
    (
        format!("{}…", head.trim_end_matches([' ', ',', ';', '，'])),
        true,
    )
}

/// One entry a sentence; a line break ends one too. A full stop counts only before a space and a
/// capital, so `e.g. x`, `v1.2` and `main.rs` stay whole.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = 0;
        for (i, c) in line.char_indices() {
            let end = i + c.len_utf8();
            let rest = &line[end..];
            let stop = match c {
                '。' | '！' | '？' => true, // lang: as-is
                '.' | '!' | '?' => rest
                    .strip_prefix(' ')
                    .and_then(|r| r.chars().next())
                    .is_some_and(|n| n.is_uppercase() || !n.is_ascii()),
                _ => false,
            };
            if stop {
                out.push(line[start..end].trim().to_owned());
                start = end;
            }
        }
        out.push(line[start..].trim().to_owned());
    }
    out.retain(|s| !s.is_empty());
    out
}

/// A long text on a card, folded: its start and its last sentence, where a question usually is.
/// `None` when it is short enough to show whole.
#[must_use]
pub fn squeeze(text: &str) -> Option<String> {
    const LINES: usize = 12;
    const COLUMNS: usize = 45;
    let tall = |s: &str| -> usize {
        s.lines()
            .map(|l| {
                let w: usize = l.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
                w.div_ceil(COLUMNS).max(1)
            })
            .sum()
    };
    if tall(text) <= LINES {
        return None;
    }
    let mut head = String::new();
    for line in text.lines() {
        let room = (LINES / 2).saturating_sub(tall(&head));
        if room == 0 {
            break;
        }
        if !head.is_empty() {
            head.push('\n');
        }
        head.push_str(&clip(line, room * COLUMNS).0);
    }
    let last = sentences(text).pop().unwrap_or_default();
    let (last, _) = clip(&last, 4 * COLUMNS);
    Some(format!("{}\n\n{last}", cut_off(&head)))
}

/// `head` with a mark that more follows, on its last line: on a line of its own the mark looked
/// like a stray dash (12/24). What comes next is a paragraph apart, not part of a list's last point.
fn cut_off(head: &str) -> String {
    let head = head.trim_end();
    let fence = |l: &str| l.trim_start().starts_with("```");
    if head.lines().filter(|l| fence(l)).count() % 2 == 1 {
        return format!("{head}\n…\n```");
    }
    if head.ends_with('…') {
        head.to_owned()
    } else if head.lines().last().is_some_and(fence) {
        format!("{head}\n\n…")
    } else {
        format!("{head} …")
    }
}

#[cfg(test)]
#[path = "verdict_tests.rs"]
mod tests;
