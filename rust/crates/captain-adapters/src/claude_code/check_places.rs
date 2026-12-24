//! Where a check runs. One that passed in a copy of the repository, or while the work was stashed,
//! says nothing about the task's files. What a shell line does cannot be known in general, so this
//! knows the plain forms; anything else is no proof, and the verifier runs the check itself.
//!
//! Agents often change files and test them in one line. What comes before the first check may do
//! anything to the files: the check ran on what it left, which is what the line leaves too, as long
//! as nothing after the check writes.

use std::iter::Peekable;
use std::path::{Component, Path, PathBuf};
use std::str::Chars;

/// Beside a check, these leave the files it looks at alone.
const HARMLESS: [&str; 12] = [
    "echo", "printf", "export", "set", "source", ".", "true", "pwd", "ls", "mkdir", "which", "date",
];
/// They read what a check printed. Where they write it is of no interest.
const READERS: [&str; 11] = [
    "tail", "head", "grep", "egrep", "rg", "tee", "cat", "sort", "uniq", "wc", "cut",
];
/// They install or build what a check needs.
const TOOLS: [&str; 18] = [
    "npm", "pnpm", "yarn", "bun", "corepack", "pip", "pip3", "uv", "poetry", "go", "cargo", "make",
    "just", "task", "mvn", "gradle", "bundle", "dotnet",
];
/// Of git, what changes nothing.
const LOOKS: [&str; 5] = ["status", "log", "diff", "show", "rev-parse"];
/// With these the shell itself does not do what the words after them say, or not here.
const SHELL: [&str; 24] = [
    "!", "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "[[", "function", "exit", "return", "exec", "eval", "trap", "alias", "pushd", "popd", "break",
];

/// One command of a line, and the `&&`, `;`, `|`… that stands before it.
#[derive(Debug, Default)]
struct Part {
    op: String,
    words: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Where {
    /// The directories the checks ran in and every path they name.
    pub places: Vec<PathBuf>,
    /// Something before the first check may have changed files: it saw those the line left.
    pub edits: bool,
    /// Whether the shell's exit code is that of every check in it.
    pub sure: bool,
}

/// The word after `<<`, which ends the text that is handed to a command.
fn here_end(chars: &mut Peekable<Chars<'_>>) -> Option<String> {
    chars.next_if_eq(&'-');
    while chars.next_if(|c| *c == ' ').is_some() {}
    let mut end = String::new();
    while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !";|&<>()".contains(*c)) {
        if !matches!(c, '\'' | '"' | '\\') {
            end.push(c);
        }
    }
    (!end.is_empty()).then_some(end)
}

/// Past that text. `None`: it never ends.
fn skip_here(chars: &mut Peekable<Chars<'_>>, end: &str) -> Option<()> {
    loop {
        let mut line = String::new();
        loop {
            match chars.next() {
                Some('\n') => break,
                Some(c) => line.push(c),
                None if line.trim_start_matches('\t') == end => return Some(()),
                None => return None,
            }
        }
        if line.trim_start_matches('\t') == end {
            return Some(());
        }
    }
}

/// The commands of a shell line, in words without their quotes. `None`: it holds something whose
/// effect is not known, such as a variable or a subshell. The last may be empty: what follows `&`.
fn commands(line: &str) -> Option<Vec<Part>> {
    let mut all = vec![Part::default()];
    let mut here = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    let mut quote = None;
    let mut last = ' ';
    while let Some(c) = chars.next() {
        let before = std::mem::replace(&mut last, c);
        if c == '`' && quote != Some('\'') {
            return None;
        }
        if c == '$' && quote != Some('\'') {
            let next = chars.peek().copied().unwrap_or(' ');
            if next.is_alphanumeric() || matches!(next, '_' | '{' | '(' | '@' | '*') {
                return None;
            }
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.get_or_insert_default().push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            '\\' => match chars.next()? {
                // The line goes on.
                '\n' => {}
                next => word.get_or_insert_default().push(next),
            },
            '(' | ')' | '{' | '}' => return None,
            // `2>&1`, `&>file`: no end of a command.
            '&' if before == '>' || chars.peek() == Some(&'>') => {
                word.get_or_insert_default().push(c);
            }
            '<' if chars.next_if_eq(&'<').is_some() => {
                if chars.next_if_eq(&'<').is_none() {
                    here.push(here_end(&mut chars)?);
                }
            }
            ';' | '|' | '&' | '\n' => {
                all.last_mut()?.words.extend(word.take());
                if !all.last()?.words.is_empty() {
                    all.push(Part::default());
                }
                // A line break after `&&` says nothing more.
                let op = &mut all.last_mut()?.op;
                if c != '\n' || op.is_empty() {
                    op.push(c);
                }
                if c == '\n' {
                    for end in here.drain(..) {
                        skip_here(&mut chars, &end)?;
                    }
                }
            }
            '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            c if c.is_whitespace() => all.last_mut()?.words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    all.last_mut()?.words.extend(word);
    (quote.is_none() && here.is_empty()).then_some(all)
}

/// `>file`, `2>`: whether it is one, and whether the file is the next word.
fn redirect(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&');
    rest.starts_with('>')
        .then(|| rest.trim_matches('>').is_empty())
}

/// `path` as seen from `dir`, without looking at the disk.
fn from(dir: &Path, path: &str) -> PathBuf {
    let mut at = dir.to_owned();
    for part in Path::new(path).components() {
        match part {
            Component::ParentDir => {
                at.pop();
            }
            Component::CurDir => {}
            part => at.push(part),
        }
    }
    at
}

/// The paths a word may name: `--prefix=../app`, `-C/app`, `NAME=/app`.
fn paths(word: &str) -> impl Iterator<Item = &str> {
    word.split(['=', ':', ',']).map(|part| {
        let short = part.starts_with('-') && !part.starts_with("--");
        part.get(2..).filter(|_| short).unwrap_or(part)
    })
}

/// Without redirections, and whether one of them writes a file.
fn without_redirects(words: Vec<String>) -> (Vec<String>, bool) {
    let mut kept = Vec::new();
    let (mut skip, mut writes) = (false, false);
    for word in words {
        if std::mem::take(&mut skip) {
            writes |= word != "/dev/null";
            continue;
        }
        match redirect(&word) {
            Some(true) => skip = true,
            Some(false) => writes |= !word.contains(">&") && !word.ends_with(">/dev/null"),
            None => kept.push(word),
        }
    }
    (kept, writes)
}

/// A formatter, or a linter that repairs: a check that changes files.
fn repairs(words: &[String]) -> bool {
    let has = |parts: &[&str]| words.iter().any(|w| parts.iter().any(|p| w.contains(p)));
    has(&["fmt", "format", "fix", "--write"]) && !has(&["check"])
}

/// Where the checks of a line ran, from `cwd`. `None`: what they looked at is not known.
/// `is_check` tells one of its commands from another.
pub(super) fn places(line: &str, cwd: &str, is_check: impl Fn(&str) -> bool) -> Option<Where> {
    let mut dir = PathBuf::from(cwd);
    let mut out = Where {
        places: vec![dir.clone()],
        edits: false,
        sure: true,
    };
    // Whether a check ran; one that repairs; something in the background.
    let (mut checked, mut repaired, mut behind) = (false, false, false);
    for Part { op, words } in commands(line)? {
        // What comes after a check hides its exit code, or `||` whether it ran at all.
        out.sure &= if checked || repaired {
            matches!(op.as_str(), "&&") || (words.is_empty() && op != "&")
        } else {
            op != "||"
        };
        behind |= op == "&";
        let (kept, writes) = without_redirects(words);
        let Some(program) = kept.first().map(String::as_str) else {
            continue;
        };
        if SHELL.contains(&program) {
            return None;
        }
        // From here on nothing may write: the files the check saw are known only by what is left.
        let settled = out.edits && checked;
        if settled && writes && !op.starts_with('|') {
            return None;
        }
        let second = kept.get(1).map_or("", String::as_str);
        if READERS.contains(&program) || (program == "git" && LOOKS.contains(&second)) {
            out.edits |= writes && !checked;
            continue;
        }
        // A commit after the check changes no file.
        if checked && !out.edits && program == "git" && matches!(second, "add" | "commit") {
            continue;
        }
        if program == "cd" {
            // `cd` alone goes home, `cd -` back.
            if kept.len() != 2 || second.starts_with(['~', '-']) {
                return None;
            }
            dir = from(&dir, second);
            out.places.push(dir.clone());
            continue;
        }
        // `./gradlew`, `node_modules/.bin/vitest` are checks where they match as one. The first
        // word decides: `foo '; make test'` runs no test.
        let check = is_check(&kept.join(" ").replace([';', '&', '|', '(', '\n'], "_"));
        let tool = TOOLS.contains(&program);
        if !check && !tool && !HARMLESS.contains(&program) {
            if checked {
                return None;
            }
            out.edits = true;
            continue;
        }
        let repair = check && repairs(&kept);
        if settled && (repair || !check && tool) {
            return None;
        }
        checked |= check && !repair;
        repaired |= repair;
        out.edits |= !checked && writes || !settled && check && !repair && repaired;
        for path in kept.iter().flat_map(|w| paths(w)) {
            if path.starts_with('~') {
                return None;
            }
            out.places.push(from(&dir, path));
        }
    }
    ((checked || repaired) && !(out.edits && behind)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::super::check_call::is_check;
    use super::*;

    fn go(line: &str) -> Option<Where> {
        places(line, "/w", is_check)
    }

    fn inside(line: &str) -> bool {
        go(line).is_some_and(|w| w.places.iter().all(|p| p.starts_with("/w")))
    }

    #[test]
    fn a_check_on_the_tasks_own_files_counts() {
        for line in [
            "make test",
            "cd app && make test 2>&1 | tail -20",
            "cd /w/app && npm ci && make test > /tmp/out.txt 2>&1; echo \"exit $?\"",
            "CI=1 make test NAME=a",
            "make -C app test",
            "vitest run -t 'a|b $x (c)'",
            "make test \\\n  --jobs 4",
            "cd app && cd .. && make test",
            "git status && make test",
        ] {
            assert!(inside(line), "{line}: {:?}", go(line));
            assert!(!go(line).unwrap().edits, "{line}");
        }
    }

    #[test]
    fn a_check_after_the_edits_of_its_line_saw_what_the_line_left() {
        for line in [
            "sed -i 's/a/b/' src/a.py && make test",
            "cat > src/a.py <<'EOF'\nx = $(y) `z` 'don't\ncd /copy\nEOF\nmake test 2>&1 | tail -20",
            "python3 - <<EOF\nopen('a', 'w')\nEOF\ncd app && make test",
            "echo x > src/a.py; make test",
            "git stash && make test",
            "cargo fmt && cargo test",
            "# first\nperl -pi -e 1 a.pl # it's needed\nmake lint && make test",
            "sed -i s/a/b/ a.py && make test > /tmp/out.txt 2>&1; tail -5 /tmp/out.txt",
        ] {
            assert!(inside(line), "{line}: {:?}", go(line));
            assert!(go(line).unwrap().edits, "{line}");
        }
    }

    #[test]
    fn a_check_with_writes_after_it_saw_other_files() {
        for line in [
            "sed -i s/a/b/ a.py && make test && sed -i s/b/c/ a.py",
            "sed -i s/a/b/ a.py && make test; git checkout -- a.py",
            "sed -i s/a/b/ a.py && make test && echo x > a.py",
            "sed -i s/a/b/ a.py && make test && cargo fmt",
            "cat > a.py <<E\nx\nE\nmake test\ncat > a.py <<E\ny\nE",
            "python3 edit.py & make test",
            "make test && python3 edit.py",
            "exit 0; make test",
            "cat <<E\nmake test\nE",
            "cat <<E\nmake test",
        ] {
            assert!(!inside(line), "{line}: {:?}", go(line));
        }
        // The files before and after are compared for these.
        for line in ["make test && cargo fmt", "make test && git commit -qam x"] {
            assert!(!go(line).unwrap().edits, "{line}");
        }
    }

    #[test]
    fn the_exit_code_is_the_checks_unless_something_hides_it() {
        for (line, sure) in [
            ("sed -i s/a/b/ a.py\nmake test", true),
            ("cd app; make lint && make test", true),
            ("python3 x.py || make test", false),
            ("make lint; make test", false),
            ("sed -i s/a/b/ a.py && make test | tail", false),
        ] {
            assert_eq!(go(line).unwrap().sure, sure, "{line}");
        }
    }

    #[test]
    fn a_check_of_other_files_or_of_unknown_ones_does_not() {
        for line in [
            "cd /copy && make test",
            "cd .. && make test",
            "cd app/../../copy && make test",
            "cd ~/copy && make test",
            "cd && make test",
            "cd $BASE && make test",
            "cd \"$(mktemp -d)\" && make test",
            "make -C /copy test",
            "make -C/copy test",
            "make --directory=../copy test",
            "cargo test --manifest-path /copy/Cargo.toml",
            "npm --prefix ../copy test",
            "git stash && make test && git stash pop",
            "! make test",
            "(cd /copy; make test)",
            "pushd /copy && make test",
            "sh -c 'cd /copy; make test'",
            "make test 'unclosed",
        ] {
            assert!(!inside(line), "{line}: {:?}", go(line));
        }
    }
}
