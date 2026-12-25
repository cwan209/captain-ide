//! What Captain and the person name in the chat becomes a link where the app knows what is meant
//! (Luke 12/22: "no links"): a task by its title or id, a pull request (`o/r#12`, `#12`,
//! `PR 12`), a ticket (`ABC-12`). Only what is known links: tasks from the store, addresses from
//! the ones already written in the chat and the briefs. A guessed address would open nothing.
//!
//! One form for a reference, written by Captain, by the input box and here:
//! `[title](captain://task/<id>)` for a task, the real address for anything on the web.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use super::mention::links as links_in;

pub(super) const TASK: &str = "captain://task/";

/// `[title](captain://task/<id>)`, for any title.
#[must_use]
pub fn task_link(title: &str, id: &str) -> String {
    link(title, &format!("{TASK}{id}"))
}

/// `[title](url)`, for any title.
#[must_use]
pub fn link(title: &str, url: &str) -> String {
    let mut text = String::with_capacity(title.len());
    for c in title.chars() {
        if matches!(c, '[' | ']' | '\\') {
            text.push('\\');
        }
        text.push(if c.is_control() { ' ' } else { c });
    }
    format!("[{text}]({url})")
}

/// `text` with every link as its words alone, for a line that is no Markdown: a closed card showed
/// `[#3 Overdue](https://github.com/…` (real Claude, 12/25).
#[must_use]
pub fn unlinked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, from)) = rest.split_once('[') {
        out.push_str(before);
        if let Some((words, after)) = words_of_link(from) {
            out.push_str(&words);
            rest = after;
        } else {
            out.push('[');
            rest = from;
        }
    }
    out + rest
}

/// The words of the link that `from` begins with, behind its `[`, and what follows the link.
fn words_of_link(from: &str) -> Option<(String, &str)> {
    let mut words = String::new();
    let mut chars = from.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => words.extend(chars.next().map(|(_, c)| c)),
            '[' | '\n' => return None,
            ']' => {
                let to = from.get(at + 1..)?.strip_prefix('(')?;
                return Some((words, to.split_once(')')?.1));
            }
            c => words.push(c),
        }
    }
    None
}

/// The task id in a link's destination, as written: it may be the short form.
#[must_use]
pub fn task_id(url: &str) -> Option<&str> {
    let id = url.trim().strip_prefix(TASK)?.trim_end_matches('/');
    is_task_id(id).then_some(id)
}

fn is_task_id(s: &str) -> bool {
    s.strip_prefix("t_").is_some_and(|hex| {
        hex.len() >= SHORT && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The hex digits of a short id: the last ones of the full id, as the daemon prints it.
const SHORT: usize = 8;

/// Longer than any `owner/repo#12`. Without an end, each character of a long run of data would
/// read the rest of it again (C23).
const MAX_NAME: usize = 256;

/// The full id `id` stands for, if exactly one task has it.
#[must_use]
pub fn full_id<'a>(id: &str, tasks: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let hex = id.strip_prefix("t_")?;
    let mut found = None;
    for t in tasks {
        if t == id {
            return Some(t);
        }
        if t.ends_with(hex) && found.replace(t).is_some() {
            return None;
        }
    }
    found
}

/// Everything a name in the chat can link to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    /// Titles that name one task, longest first: "Fix login page" before "Fix login".
    titles: Vec<(Vec<char>, String)>,
    ids: Vec<String>,
    /// Every task's title, by its full id.
    names: HashMap<String, String>,
    /// Pull request addresses by `(owner/repo, number)`.
    prs: BTreeMap<(String, u64), String>,
    /// `ABC` → `https://site/browse/`.
    tickets: BTreeMap<String, String>,
    /// The shape of each task's state, by its full id.
    states: HashMap<String, &'static str>,
    /// The paths in the chat that are files; `None` takes every path for one.
    files: Option<BTreeSet<String>>,
}

impl Known {
    /// `tasks` as `(id, title)`.
    #[must_use]
    pub fn new<'a>(tasks: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut known = Self::default();
        let mut by_title: HashMap<&str, Option<&str>> = HashMap::new();
        for (id, title) in tasks {
            known.ids.push(id.to_owned());
            if !title.trim().is_empty() {
                known.names.insert(id.to_owned(), title.trim().to_owned());
            }
            by_title
                .entry(title.trim())
                .and_modify(|one| *one = None)
                .or_insert(Some(id));
        }
        known.titles = by_title
            .into_iter()
            .filter(|(title, _)| distinct(title))
            .filter_map(|(title, id)| Some((title.chars().collect(), id?.to_owned())))
            .collect();
        known
            .titles
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
        known
    }

    /// Only these paths, as written in the chat, are files.
    pub fn only_files(&mut self, files: BTreeSet<String>) {
        self.files = Some(files);
    }

    #[must_use]
    pub fn is_file(&self, path: &str) -> bool {
        self.files.as_ref().is_none_or(|f| f.contains(path))
    }

    /// Remembers how a task stands.
    pub fn stands(&mut self, id: &str, shape: &'static str) {
        self.states.insert(id.to_owned(), shape);
    }

    /// `line` with each task link led by its task's state: `[✓ Fix login](captain://task/…)`. One
    /// that shows a bare id, as Captain writes now and then, shows the title.
    #[must_use]
    pub fn with_states(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut done = 0;
        for l in links_in(line) {
            let id = task_id(l.url).and_then(|id| full_id(id, self.ids.iter().map(String::as_str)));
            let Some(id) = id else {
                continue;
            };
            let text = l.range.start + 1;
            out.push_str(&line[done..text]);
            done = text;
            if let Some(shape) = self.states.get(id) {
                out.push_str(shape);
                out.push(' ');
            }
            if is_task_id(l.label.trim_matches('`'))
                && let Some(name) = self.names.get(id)
            {
                out.push_str(&link(name, l.url)[1..]);
                done = l.range.end;
            }
        }
        out.push_str(&line[done..]);
        out
    }

    /// Remembers the addresses of pull requests and tickets in `text`.
    pub fn read_addresses(&mut self, text: &str) {
        for (at, _) in text.match_indices("https://") {
            let url = text[at..]
                .split(|c: char| c.is_whitespace() || "()<>[]\"'`|,".contains(c) || !c.is_ascii())
                .next()
                .unwrap_or_default();
            let parts: Vec<&str> = url.split('/').collect();
            match parts[..] {
                [_, _, host, owner, repo, "pull", n, ..] => {
                    if let Some(n) = leading_number(n) {
                        self.prs
                            .entry((format!("{owner}/{repo}"), n))
                            .or_insert_with(|| format!("https://{host}/{owner}/{repo}/pull/{n}"));
                    }
                }
                _ => {
                    if let Some((site, key)) = url.split_once("/browse/")
                        && let Some((project, _)) = ticket(key)
                    {
                        self.tickets
                            .entry(project.to_owned())
                            .or_insert_with(|| format!("{site}/browse/"));
                    }
                }
            }
        }
    }

    /// Whether a link to `url` that says `label` names the task by its title: words, whatever
    /// marks they hold.
    #[must_use]
    pub fn is_title(&self, url: &str, label: &str) -> bool {
        task_id(url)
            .and_then(|id| full_id(id, self.ids.iter().map(String::as_str)))
            .and_then(|id| self.names.get(id))
            .is_some_and(|title| title == label.trim())
    }

    /// Where `text`, whole, leads.
    #[must_use]
    pub fn exact(&self, text: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        self.at(&chars, 0)
            .filter(|(end, _)| *end == chars.len())
            .map(|(_, dest)| dest)
    }

    /// The first name in `text` from character `from` on, and where it leads.
    #[must_use]
    pub fn next(&self, text: &[char], from: usize) -> Option<(Range<usize>, String)> {
        (from..text.len()).find_map(|i| self.at(text, i).map(|(end, dest)| (i..end, dest)))
    }

    /// A name that starts at character `i`: its end and where it leads.
    fn at(&self, text: &[char], i: usize) -> Option<(usize, String)> {
        let before = i.checked_sub(1).map(|b| text[b]);
        if text[i].is_ascii_alphanumeric() && before.is_some_and(in_word) {
            return None;
        }
        for (title, id) in &self.titles {
            let end = i + title.len();
            if text.get(i..end) == Some(title) && ends_word(text, end) {
                return Some((end, format!("{TASK}{id}")));
            }
        }
        // Ids, PRs and tickets are ASCII: bytes and characters count the same.
        let word: String = text[i..]
            .iter()
            .take(MAX_NAME + 1)
            .take_while(|c| c.is_ascii_alphanumeric() || "_-./#".contains(**c))
            .collect();
        if word.len() > MAX_NAME {
            return None;
        }
        let word = word.trim_end_matches(['.', '-', '/', '#']);
        let end = i + word.len();
        if word.is_empty() || !ends_word(text, end) {
            return None;
        }
        if is_task_id(word) {
            let id = full_id(word, self.ids.iter().map(String::as_str))?;
            return Some((end, format!("{TASK}{id}")));
        }
        if let Some((project, rest)) = ticket(word) {
            let site = self.tickets.get(project).filter(|_| rest.is_empty())?;
            return Some((end, format!("{site}{word}")));
        }
        if word == "PR" {
            let digits: String = text
                .get(end + 1..)?
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            let to = end + 1 + digits.len();
            let spaced = text[end] == ' ' && ends_word(text, to);
            return Some((to, self.pr("", digits.parse().ok().filter(|_| spaced)?)?));
        }
        let (repo, n) = word.split_once('#')?;
        // `a#12` is an anchor of a page, `/#12` part of an address.
        if repo.is_empty() && before.is_some_and(|c| in_word(c) || c == '/') {
            return None;
        }
        Some((end, self.pr(repo, n.parse().ok()?)?))
    }

    /// The one known pull request with this number, in `repo` when it is given.
    fn pr(&self, repo: &str, n: u64) -> Option<String> {
        let mut hits = self
            .prs
            .iter()
            .filter(|((r, m), _)| *m == n && (repo.is_empty() || r == repo));
        let (_, url) = hits.next()?;
        hits.next().is_none().then(|| url.clone())
    }
}

/// A title that cannot be an ordinary word of a sentence: several words, or four characters of a
/// language that writes them without spaces.
fn distinct(title: &str) -> bool {
    !title.contains(['\n', '`'])
        && (title.contains(' ') || title.chars().filter(|c| !c.is_ascii()).count() >= 4)
}

/// `ABC-12…` → (`ABC`, what follows the number).
fn ticket(s: &str) -> Option<(&str, &str)> {
    let (project, rest) = s.split_once('-')?;
    let ok = project.len() >= 2
        && project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    (ok && tail.len() < rest.len()).then_some((project, tail))
}

fn leading_number(s: &str) -> Option<u64> {
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    s[..digits].parse().ok()
}

fn in_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn ends_word(text: &[char], end: usize) -> bool {
    let last = end.checked_sub(1).and_then(|l| text.get(l));
    !(last.is_some_and(char::is_ascii_alphanumeric) && text.get(end).copied().is_some_and(in_word))
}

#[cfg(test)]
mod tests;
