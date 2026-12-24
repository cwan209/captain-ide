//! What a task's branch is called: `capi/ABC-123-latency-report-7f3a`, from its ticket and its
//! title, so that a branch list or a pull request page says what the work is. It was the task's
//! whole id before, which told nobody anything, colleagues least of all (Luke, 12/24).
//!
//! The name is made once, with the branch, and the worktree record keeps it: a title that changes
//! later renames nothing, and branches from before keep the name they have, `captain/…` ones too.
//!
//! The last four digits of the task's id are always there. A name without them could not be
//! checked: another Captain, a deleted task or a PR closed long ago may have used it, and GitHub
//! finds a branch's PRs by name alone.

use std::path::Path;
use std::sync::LazyLock;

use captain_core::Task;
use captain_protocol::CaptainError;
use regex::Regex;

use super::{RepoWrites, Worktrees, has_han};

const PREFIX: &str = "capi/";
/// What it was before the product was renamed (Luke, 12/24). Those branches are still ours.
const OLD_PREFIX: &str = "captain/";
/// Where to look for branches of ours.
pub const HEADS: [&str; 2] = ["refs/heads/capi/", "refs/heads/captain/"];
/// Of the words from the title. Enough for the four words Captain gives a title.
const MAX_WORDS: usize = 40;

/// Like a Jira key. `regex` cannot look around, so [`tickets_in`] checks its neighbours.
static TICKET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("[A-Z][A-Z0-9]{1,9}-[1-9][0-9]{0,6}").ok());

/// Written like a ticket, and never one.
const NOT_TICKETS: &[&str] = &[
    "AES", "CP", "CVE", "CWE", "ECMA", "ES", "GPT", "HTTP", "ISO", "MD", "PEP", "RFC", "RSA",
    "SHA", "TLS", "UTF",
];

/// What branches were called before they had readable names, and what a task without a branch
/// answers to: no such branch exists then.
fn by_id(task_id: &str) -> String {
    format!("{OLD_PREFIX}{task_id}")
}

/// What follows the prefix in the name of a branch some Captain made, for whatever it was.
#[must_use]
pub fn after_prefix(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX)
        .or_else(|| name.strip_prefix(OLD_PREFIX))
}

/// A branch some Captain made for a task, also one of another home or of a deleted task.
#[must_use]
pub fn is_task_branch(name: &str) -> bool {
    after_prefix(name).is_some_and(|n| !n.is_empty()) && !super::is_trial_branch(name)
}

fn tickets_in(text: &str) -> Vec<&str> {
    let Some(re) = TICKET.as_ref() else {
        return Vec::new();
    };
    let part_of_word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let found = re
        .find_iter(text)
        .filter(|m| {
            !text[..m.start()].ends_with(part_of_word) && !text[m.end()..].starts_with(part_of_word)
        })
        .map(|m| m.as_str())
        .filter(|t| {
            t.split_once('-')
                .is_some_and(|(key, _)| !NOT_TICKETS.contains(&key))
        });
    let mut out = Vec::new();
    for t in found {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The ticket of the first of `tasks` that has one: in a title, else as the only one its brief
/// names. A brief that names several says which are related, not which is its own.
fn ticket(tasks: &[Task]) -> Option<String> {
    let titled = tasks
        .iter()
        .find_map(|t| tickets_in(&t.title).first().copied());
    let found = titled.or_else(|| {
        tasks
            .iter()
            .find_map(|t| match tickets_in(&t.brief).as_slice() {
                [only] => Some(*only),
                _ => None,
            })
    });
    found.map(str::to_owned)
}

/// Lower-case words of `title` joined by `-`, as many as fit. Letters other than a–z are left out,
/// Chinese ones too unless `chinese`: accents are spelled in two ways, and macOS mixes them up.
fn words(title: &str, chinese: bool) -> String {
    let mut spelled = String::new();
    for c in title.chars().filter(|c| !matches!(c, '\'' | '’')) {
        if c.is_ascii_alphanumeric() {
            spelled.push(c.to_ascii_lowercase());
        } else if chinese && has_han(c.encode_utf8(&mut [0; 4])) {
            spelled.push(c);
        } else {
            spelled.push(' ');
        }
    }
    let mut out = String::new();
    // Agents may not push `*-try-*`, the branches of an eval: "try catch" must not look like one.
    for word in spelled.split_whitespace().filter(|w| *w != "try") {
        let len = out.chars().count();
        if len == 0 {
            out.extend(word.chars().take(MAX_WORDS));
        } else if len + 1 + word.chars().count() <= MAX_WORDS {
            out.push('-');
            out.push_str(word);
        } else {
            break;
        }
    }
    out
}

/// The name for the first of `tasks`, the others being the tasks above it, with `digits` of its id.
fn name(tasks: &[Task], chinese: bool, digits: usize) -> Option<String> {
    let task = tasks.first()?;
    let ticket = ticket(tasks);
    let title = match &ticket {
        Some(t) => task.title.replace(t.as_str(), " "),
        None => task.title.clone(),
    };
    let said = words(&title, chinese);
    let mut parts: Vec<&str> = ticket.iter().map(String::as_str).collect();
    parts.extend((!said.is_empty()).then_some(said.as_str()));
    // Nothing but the digits tells these apart.
    let digits = if parts.is_empty() {
        digits.max(8)
    } else {
        digits
    };
    if parts.is_empty() {
        parts.push("task");
    }
    let end = task.id.get(task.id.len().checked_sub(digits)?..)?;
    parts.push(end);
    Some(format!("{PREFIX}{}", parts.join("-")))
}

/// Whether the branch `name` could be that of the task `id`: it ends like its id.
pub(super) fn may_be_of(name: &str, id: &str) -> bool {
    after_prefix(name)
        .and_then(|n| n.rsplit('-').next())
        .is_some_and(|end| end.len() >= 4 && id.ends_with(end))
}

fn tickets_in(text: &str) -> Vec<&str> {
    let Some(re) = TICKET.as_ref() else {
        return Vec::new();
    };
    let part_of_word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let found = re
        .find_iter(text)
        .filter(|m| {
            !text[..m.start()].ends_with(part_of_word) && !text[m.end()..].starts_with(part_of_word)
        })
        .map(|m| m.as_str())
        .filter(|t| {
            t.split_once('-')
                .is_some_and(|(key, _)| !NOT_TICKETS.contains(&key))
        });
    let mut out = Vec::new();
    for t in found {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The ticket of the first of `tasks` that has one: in a title, else as the only one its brief
/// names. A brief that names several says which are related, not which is its own.
fn ticket(tasks: &[Task]) -> Option<String> {
    let titled = tasks
        .iter()
        .find_map(|t| tickets_in(&t.title).first().copied());
    let found = titled.or_else(|| {
        tasks
            .iter()
            .find_map(|t| match tickets_in(&t.brief).as_slice() {
                [only] => Some(*only),
                _ => None,
            })
    });
    found.map(str::to_owned)
}

/// Lower-case words of `title` joined by `-`, as many as fit. Letters other than a–z are left out,
/// Chinese ones too unless `chinese`: accents are spelled in two ways, and macOS mixes them up.
fn words(title: &str, chinese: bool) -> String {
    let mut spelled = String::new();
    for c in title.chars().filter(|c| !matches!(c, '\'' | '’')) {
        if c.is_ascii_alphanumeric() {
            spelled.push(c.to_ascii_lowercase());
        } else if chinese && has_han(c.encode_utf8(&mut [0; 4])) {
            spelled.push(c);
        } else {
            spelled.push(' ');
        }
    }
    let mut out = String::new();
    // Agents may not push `*-try-*`, the branches of an eval: "try catch" must not look like one.
    for word in spelled.split_whitespace().filter(|w| *w != "try") {
        let len = out.chars().count();
        if len == 0 {
            out.extend(word.chars().take(MAX_WORDS));
        } else if len + 1 + word.chars().count() <= MAX_WORDS {
            out.push('-');
            out.push_str(word);
        } else {
            break;
        }
    }
    out
}

/// The name for the first of `tasks`, the others being the tasks above it, with `digits` of its id.
fn name(tasks: &[Task], chinese: bool, digits: usize) -> Option<String> {
    let task = tasks.first()?;
    let ticket = ticket(tasks);
    let title = match &ticket {
        Some(t) => task.title.replace(t.as_str(), " "),
        None => task.title.clone(),
    };
    let said = words(&title, chinese);
    let mut parts: Vec<&str> = ticket.iter().map(String::as_str).collect();
    parts.extend((!said.is_empty()).then_some(said.as_str()));
    // Nothing but the digits tells these apart.
    let digits = if parts.is_empty() {
        digits.max(8)
    } else {
        digits
    };
    if parts.is_empty() {
        parts.push("task");
    }
    let end = task.id.get(task.id.len().checked_sub(digits)?..)?;
    parts.push(end);
    Some(format!("{PREFIX}{}", parts.join("-")))
}

/// Whether the branch `name` could be that of the task `id`: it ends like its id.
pub(super) fn may_be_of(name: &str, id: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|n| n.rsplit('-').next())
        .is_some_and(|end| end.len() >= 4 && id.ends_with(end))
}

impl Worktrees {
    /// The task's branch, whether it is there or not. Reads the store: never from inside a query.
    #[must_use]
    pub fn branch_of(&self, task_id: &str) -> String {
        match self.record_of(task_id) {
            Ok(Some(rec)) => rec.branch,
            Ok(None) => by_id(task_id),
            Err(e) => {
                tracing::warn!(task = task_id, error = %e, "could not look up the task's branch");
                by_id(task_id)
            }
        }
    }

    /// The same for a task whose branch is about to be made: what it will be called. One that is
    /// there already under that name was made for it, by a daemon that ended before it wrote that
    /// down.
    pub(super) async fn branch_for(
        &self,
        task_id: &str,
        repo: &Path,
    ) -> Result<String, CaptainError> {
        if let Some(rec) = self.record_of(task_id)? {
            return Ok(rec.branch);
        }
        let old = by_id(task_id);
        if self.branch_exists(repo, &old).await {
            return Ok(old);
        }
        let mut tasks = vec![self.task(task_id)?];
        while let Some(above) = tasks.last().and_then(|t| t.parent_id.clone()) {
            tasks.push(self.task(&above)?);
        }
        let chinese = has_han(&tasks[0].title)
            && self.repo_writes(task_id).await != Some(RepoWrites::NoChinese);
        for digits in [4, 8, 16] {
            if let Some(name) = name(&tasks, chinese, digits)
                && self.store().query(|c| c.task_of_branch(&name))?.is_none()
            {
                return Ok(name);
            }
        }
        Ok(format!("{PREFIX}{task_id}"))
    }
}

#[cfg(test)]
mod tests;
