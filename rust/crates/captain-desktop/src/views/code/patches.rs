//! One-file patches the code tab already has, so switching files shows a diff at once instead of
//! waiting for a daemon round trip (a `code.diff` with a path re-lists the whole node first).
//! A patch is kept with the file's line in the list it came from; when that line changes (new
//! commits, other counts, another base) the patch is stale and fetched again. No GPUI here.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::model::{ChangedFile, DiffResult, FileStatus};

/// Patches fetched ahead after a list arrives: the first files a person is likely to open.
/// Each one costs the daemon a re-list plus one `git diff`, so a huge change set is not fetched
/// whole.
pub const PREFETCH_MAX: usize = 40;

/// Kept patches across nodes; past this the oldest node's go first.
pub const KEEP_MAX: usize = 300;

/// What a file's patch depends on, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sig {
    base: Option<String>,
    head: Option<String>,
    old_path: Option<String>,
    status: FileStatus,
    additions: Option<u64>,
    deletions: Option<u64>,
}

impl Sig {
    #[must_use]
    pub fn of(d: &DiffResult, f: &ChangedFile) -> Self {
        Self {
            base: d.base.clone(),
            head: d.head.clone(),
            old_path: f.old_path.clone(),
            status: f.status,
            additions: f.additions,
            deletions: f.deletions,
        }
    }
}

/// A file's line in the node's last list, if it is there.
#[must_use]
pub fn sig_in(d: &DiffResult, path: &str) -> Option<Sig> {
    d.files
        .iter()
        .find(|f| f.path == path)
        .map(|f| Sig::of(d, f))
}

/// Whether a patch got as far as its first changed lines: one cut inside a very long first line (a
/// minified file) has only its head.
#[must_use]
pub fn has_lines(patch: &str) -> bool {
    let mut lines = patch.lines().skip_while(|l| !l.starts_with("@@ "));
    lines.nth(1).is_some()
}

/// One file's patch as the daemon sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub text: Arc<str>,
    /// Longer than the daemon sends: the rest is missing.
    pub cut: bool,
}

impl Patch {
    /// `None`: a binary file, which has no text to compare.
    #[must_use]
    pub fn of(d: DiffResult) -> Option<Self> {
        let mut text = d.patch?;
        // Cut anywhere, also within a line: half a line would read as a whole one.
        if d.truncated {
            text.truncate(text.rfind('\n').map_or(0, |i| i + 1));
        }
        Some(Self {
            text: text.into(),
            cut: d.truncated,
        })
    }
}

#[derive(Debug)]
struct Entry {
    sig: Option<Sig>,
    patch: Patch,
}

#[derive(Debug, Default)]
pub struct Patches {
    entries: HashMap<(String, String), Entry>,
    /// Nodes in the order their patches were first kept, for [`KEEP_MAX`].
    order: VecDeque<String>,
    /// Patches still to fetch ahead: (node, path).
    queue: VecDeque<(String, String)>,
}

impl Patches {
    /// The kept patch, when the list still shows the file as it was when the patch was fetched.
    #[must_use]
    pub fn fresh(&self, task: &str, path: &str, now: Option<&Sig>) -> Option<Patch> {
        let e = self.entries.get(&(task.to_owned(), path.to_owned()))?;
        (e.sig.as_ref() == now).then(|| e.patch.clone())
    }

    /// Keep a fetched patch. `sig`: the file's line in the list at the time it was asked for.
    pub fn put(&mut self, task: &str, path: &str, sig: Option<Sig>, got: Patch) {
        if !self.order.iter().any(|t| t == task) {
            self.order.push_back(task.to_owned());
        }
        self.entries.insert(
            (task.to_owned(), path.to_owned()),
            Entry { sig, patch: got },
        );
        while self.entries.len() > KEEP_MAX && self.order.len() > 1 {
            if let Some(old) = self.order.pop_front() {
                self.entries.retain(|(t, _), _| t != &old);
            }
        }
    }

    /// A new list for a node: queue the patches it lacks or that went stale, in list order, and
    /// drop the queue of any other node (the person left it).
    pub fn plan(&mut self, d: &DiffResult) {
        self.queue.clear();
        let wanted = d
            .files
            .iter()
            .filter(|f| !f.binary)
            .filter(|f| {
                self.fresh(&d.task_id, &f.path, Some(&Sig::of(d, f)))
                    .is_none()
            })
            .take(PREFETCH_MAX)
            .map(|f| (d.task_id.clone(), f.path.clone()))
            .collect::<Vec<_>>();
        self.queue.extend(wanted);
    }

    /// The next patch to fetch ahead.
    pub fn take_next(&mut self) -> Option<(String, String)> {
        self.queue.pop_front()
    }

    /// The person opened a file: no need to fetch it ahead too.
    pub fn unqueue(&mut self, task: &str, path: &str) {
        self.queue.retain(|(t, p)| !(t == task && p == path));
    }
}
