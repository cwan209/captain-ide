//! A file that is itself a patch (`gh pr diff 12 > pr.diff`, a `.patch` in the repository): drawn
//! as one more added file, each line had two signs and all of it was green (Luke 12/24). Here: is
//! a text one, and which of its lines is which line of the files in it, so that a comment on the
//! drawn diff points at the patch file itself. No GPUI here.

use std::ops::RangeInclusive;
use std::path::Path;

use super::model::FileStatus;
use super::review::Side;

/// Lines before the first file: `git format-patch` puts the commit's message there.
const LEAD: usize = 200;

/// Whether the name says that the file is a patch.
#[must_use]
pub fn named(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("patch") || e.eq_ignore_ascii_case("diff"))
}

/// Whether `text` is a patch: one by its name may start with a commit's message, any other must
/// start as a diff does, so that a document that quotes one stays a document.
#[must_use]
pub fn is_patch(path: &str, text: &str) -> bool {
    let mut lines = text.lines().skip_while(|l| l.trim().is_empty());
    if named(path) {
        return lines
            .take(LEAD)
            .any(|l| l.starts_with("diff --git ") || l.starts_with("@@ -"));
    }
    match lines.next() {
        Some(l) if l.starts_with("diff --git ") => true,
        Some(l) if l.starts_with("--- ") => lines.next().is_some_and(|l| l.starts_with("+++ ")),
        _ => false,
    }
}

/// The changed file in full, out of its patch, and the side its text is on: a new one's lines are
/// all there, and so are a deleted one's. `None` for a change to part of a file.
#[must_use]
pub fn from_whole(patch: &str, status: FileStatus) -> Option<(String, Side)> {
    let (side, sign) = match status {
        FileStatus::Added | FileStatus::Untracked => (Side::New, '+'),
        FileStatus::Deleted => (Side::Old, '-'),
        _ => return None,
    };
    let text = body(patch, sign)?;
    Some((text, side))
}

/// Every line with `sign` in a patch of one hunk; `None` when there is any other line.
fn body(patch: &str, sign: char) -> Option<String> {
    let mut lines = patch
        .split('\n')
        .skip_while(|l| !l.starts_with("@@ "))
        .skip(1);
    let mut out = String::new();
    lines.try_for_each(|l| {
        if l.is_empty() || l.starts_with('\\') {
            return Some(());
        }
        out.push_str(l.strip_prefix(sign)?);
        out.push('\n');
        Some(())
    })?;
    (!out.is_empty()).then_some(out)
}

/// One line of a file in the patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Line {
    /// Its number in the patch file.
    at: u32,
    /// Which of the patch's files it is in, and its number on each side there.
    file: usize,
    old: Option<u32>,
    new: Option<u32>,
}

/// Where the lines of a patch file are in the diff it draws.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lines {
    all: Vec<Line>,
    files: usize,
}

/// First number and count of each side of a `@@ -a,b +c,d @@` line.
fn hunk(header: &str) -> Option<[(u32, u32); 2]> {
    let mut words = header.strip_prefix("@@ ")?.split_whitespace();
    let mut side = |sign: char| {
        let word = words.next()?.strip_prefix(sign)?;
        let (from, count) = word.split_once(',').unwrap_or((word, "1"));
        Some((from.parse().ok()?, count.parse().ok()?))
    };
    Some([side('-')?, side('+')?])
}

impl Lines {
    /// Reads a patch the way gpui-kit's parser does: a hunk is as long as its header says, so a
    /// removed line `-- x`, shown as `--- x`, starts no new file.
    #[must_use]
    pub fn of(patch: &str) -> Self {
        let mut out = Vec::new();
        // The files so far; the last one has had its `---` line.
        let (mut files, mut headers) = (0_usize, false);
        // Next numbers and lines left, on each side.
        let (mut old, mut new) = ((0, 0), (0, 0));
        for (at, l) in (1..).zip(patch.lines()) {
            if l.starts_with('\\') {
                continue;
            }
            if old.1 + new.1 > 0 {
                let (in_old, in_new) = match l.chars().next() {
                    None | Some(' ' | '\r') => (true, true),
                    Some('-') => (true, false),
                    Some('+') => (false, true),
                    // Cut short.
                    Some(_) => (false, false),
                };
                if in_old || in_new {
                    let step = |on: bool, side: &mut (u32, u32)| {
                        on.then(|| {
                            let n = side.0;
                            *side = (n + 1, side.1.saturating_sub(1));
                            n
                        })
                    };
                    out.push(Line {
                        at,
                        file: files.saturating_sub(1),
                        old: step(in_old, &mut old),
                        new: step(in_new, &mut new),
                    });
                    continue;
                }
                (old.1, new.1) = (0, 0);
            }
            if l.starts_with("diff --git ") {
                (files, headers) = (files + 1, false);
            } else if l.starts_with("--- ") {
                files += usize::from(headers || files == 0);
                headers = true;
            } else if let Some([o, n]) = hunk(l) {
                (old, new) = (o, n);
            }
        }
        Self { all: out, files }
    }

    /// How many files the patch changes.
    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    /// The patch file's line that shows line `n` of one side of a file in it.
    #[must_use]
    pub fn at(&self, file: usize, side: Side, n: u32) -> Option<u32> {
        let from = self.all.partition_point(|l| l.file < file);
        self.all[from..]
            .iter()
            .take_while(|l| l.file == file)
            .find(|l| n_on(l, side) == Some(n))
            .map(|l| l.at)
    }

    /// The patch file's lines from one drawn line to another, in either order.
    #[must_use]
    pub fn range(
        &self,
        file: usize,
        from: (Side, u32),
        to: (Side, u32),
    ) -> Option<RangeInclusive<u32>> {
        let a = self.at(file, from.0, from.1)?;
        let b = self.at(file, to.0, to.1)?;
        Some(a.min(b)..=a.max(b))
    }

    /// Where the patch file's line `at` is drawn: the file in it, the side and the number there.
    /// `None` for a line that is not drawn as code, such as `@@ …`.
    #[must_use]
    pub fn drawn(&self, at: u32) -> Option<(usize, Side, u32)> {
        let i = self.all.binary_search_by_key(&at, |l| l.at).ok()?;
        place(self.all.get(i)?)
    }

    /// The same, or the next line that is drawn: where to go for a link to `x.patch:12`.
    #[must_use]
    pub fn near(&self, at: u32) -> Option<(usize, Side, u32)> {
        let i = self.all.partition_point(|l| l.at < at);
        place(self.all.get(i).or_else(|| self.all.last())?)
    }
}

const fn n_on(l: &Line, side: Side) -> Option<u32> {
    match side {
        Side::Old => l.old,
        Side::New => l.new,
    }
}

fn place(l: &Line) -> Option<(usize, Side, u32)> {
    let new = l.new.map(|n| (l.file, Side::New, n));
    new.or_else(|| l.old.map(|n| (l.file, Side::Old, n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "diff --git a/shop/total.go b/shop/total.go\nindex 1..2 100644\n--- a/shop/total.go\n+++ b/shop/total.go\n@@ -4,3 +4,4 @@ func total() {\n a\n--- gone\n+b\n+c\n \n@@ -20 +21 @@\n-x\n+y\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n\\ No newline at end of file\n";

    #[test]
    fn a_patch_is_known_by_its_first_lines_not_by_a_quote() {
        assert!(is_patch("pr.diff", TWO) && is_patch("notes", TWO));
        assert!(is_patch(
            "a.txt",
            "\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n"
        ));
        let mail = format!("From 1a2b\nSubject: [PATCH] totals\n\n---\n{TWO}");
        assert!(is_patch("0001-totals.patch", &mail));
        assert!(!is_patch("report.md", &format!("# Review\n\n{TWO}")));
        assert!(!is_patch("a.yaml", "--- \nname: x\n"));
        assert!(!is_patch("empty.patch", "") && !is_patch("a.patch", "not one\n"));
    }

    #[test]
    fn every_line_is_found_both_ways() {
        let lines = Lines::of(TWO);
        assert_eq!(lines.files(), 2);
        // "-- gone" was removed: its line starts like a file's header.
        for (at, to) in [
            (6, (0, Side::New, 4)),
            (7, (0, Side::Old, 5)),
            (8, (0, Side::New, 5)),
            (9, (0, Side::New, 6)),
            (10, (0, Side::New, 7)),
            (12, (0, Side::Old, 20)),
            (13, (0, Side::New, 21)),
            (19, (1, Side::New, 1)),
            (20, (1, Side::New, 2)),
        ] {
            assert_eq!(lines.drawn(at), Some(to), "line {at}");
            assert_eq!(lines.at(to.0, to.1, to.2), Some(at), "line {at}");
        }
        // An unchanged line has a number on both sides.
        assert_eq!(lines.at(0, Side::Old, 6), Some(10));
        assert_eq!(lines.drawn(11), None);
        assert_eq!(lines.near(1), Some((0, Side::New, 4)));
        assert_eq!(lines.near(14), Some((1, Side::New, 1)));
        assert_eq!(lines.near(99), Some((1, Side::New, 2)));
        assert_eq!(
            lines.range(0, (Side::New, 6), (Side::Old, 5)),
            Some(7..=9),
            "a selection upwards, across the sides"
        );
    }

    #[test]
    fn a_new_or_deleted_file_is_whole_in_its_patch() {
        let outer = |sign: char, header: &str| {
            let lines = TWO.trim_end().replace('\n', &format!("\n{sign}"));
            format!("diff --git a/p b/p\n--- a/p\n+++ b/p\n@@ {header} @@\n{sign}{lines}\n")
        };
        let (text, side) = from_whole(&outer('+', "-0,0 +1,21"), FileStatus::Added).unwrap();
        assert_eq!((text.as_str(), side), (TWO, Side::New));
        let (text, side) = from_whole(&outer('-', "-1,21 +0,0"), FileStatus::Deleted).unwrap();
        assert_eq!((text.as_str(), side), (TWO, Side::Old));
        let part = "@@ -1,2 +1,2 @@\n a\n-b\n+c\n";
        assert_eq!(from_whole(part, FileStatus::Modified), None);
    }
}
