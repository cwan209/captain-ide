//! Where a check runs. One that passed in a copy of the repository, or while the work was stashed,
//! says nothing about the task's files. What a shell line does cannot be known in general, so this
//! knows the plain forms; anything else is no proof, and the verifier runs the check itself.
//!
//! Agents often change files and test them in one line. What comes before the first check may do
//! anything to the files: the check ran on what it left, which is what the line leaves too, as long
//! as nothing after the check writes. Of several checks with writes between them the last counts.

use std::iter::Peekable;
use std::path::{Component, Path, PathBuf};
use std::str::Chars;

#[path = "check_again.rs"]
mod again;

/// Stands for what only the shell knows: a variable, what a command printed.
const UNKNOWN: char = '\0';

/// They set up what a check runs with.
const SETUP: [&str; 4] = ["export", "set", "source", "."];
/// They say, look or make room, whatever paths they name.
const HARMLESS: [&str; 9] = [
    "echo", "printf", "true", "pwd", "ls", "mkdir", "which", "date", "mktemp",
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
/// Of git, what changes nothing, and what leaves the files as they are.
const LOOKS: [&str; 5] = ["status", "log", "diff", "show", "rev-parse"];
const COMMITS: [&str; 3] = ["add", "commit", "push"];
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
    /// The checks and the way to them, without what else the line did: an edit can be long.
    pub checks: String,
    /// Those that only look, to run once more.
    pub again: Option<String>,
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

/// Past `(cat <<'EOF' … )`, after its `$`: how Claude writes a commit message. False: it is none.
fn skip_message(chars: &mut Peekable<Chars<'_>>) -> Option<bool> {
    let mut ahead = chars.clone();
    if !"(cat <<".chars().all(|c| ahead.next() == Some(c)) {
        return Some(false);
    }
    let end = here_end(&mut ahead)?;
    ahead.next_if_eq(&'\n')?;
    skip_here(&mut ahead, &end)?;
    while ahead.next_if(|c| c.is_whitespace()).is_some() {}
    ahead.next_if_eq(&')')?;
    *chars = ahead;
    Some(true)
}

/// The plain words in `{…}` or `(…)`, up to `end`.
fn enclosed(chars: &mut Peekable<Chars<'_>>, end: char) -> Option<String> {
    chars.next();
    let mut inner = String::new();
    loop {
        match chars.next()? {
            c if c == end => return Some(inner),
            c if "$`(){}'\"\n;&|<>".contains(c) => return None,
            c => inner.push(c),
        }
    }
}

/// Past what follows a `$`. `None`: it may do anything. False: the `$` stands for itself, or for a
/// number as in `$?`.
fn skip_value(chars: &mut Peekable<Chars<'_>>) -> Option<bool> {
    if skip_message(chars)? {
        return Some(true);
    }
    match chars.peek().copied().unwrap_or(' ') {
        '{' => enclosed(chars, '}').map(|_| true),
        '(' => {
            let inner = enclosed(chars, ')')?;
            let first = inner.split_whitespace().next();
            let harmless = |w| HARMLESS.contains(&w) || READERS.contains(&w);
            first.is_some_and(harmless).then_some(true)
        }
        '@' | '*' => chars.next().map(|_| true),
        c if c.is_alphabetic() || c == '_' => {
            while chars
                .next_if(|c| c.is_alphanumeric() || *c == '_')
                .is_some()
            {}
            Some(true)
        }
        _ => Some(false),
    }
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
/// effect is not known. The last may be empty: what follows `&`. And whether some are in a group.
fn commands(line: &str) -> Option<(Vec<Part>, bool)> {
    let mut all = vec![Part::default()];
    let mut here = Vec::new();
    let mut grouped = false;
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    let mut quote = None;
    let mut last = ' ';
    while let Some(c) = chars.next() {
        let before = std::mem::replace(&mut last, c);
        if c == '`' && quote != Some('\'') {
            return None;
        }
        if c == '$' && quote != Some('\'') && skip_value(&mut chars)? {
            word.get_or_insert_default().push(UNKNOWN);
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                word.get_or_insert_default().push(chars.next()?);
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
            // A group. After a word it is a function.
            '(' if word.is_none() && all.last()?.words.is_empty() => grouped = true,
            ')' if grouped => all.last_mut()?.words.extend(word.take()),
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
    // What a group changes of the shell, such as its directory, ends with it.
    let moves = |p: &Part| p.words.first().is_some_and(|w| w == "cd");
    let known = quote.is_none() && here.is_empty() && !(grouped && all.iter().any(moves));
    known.then_some((all, grouped))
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

fn only_reads(program: &str, words: &[String]) -> bool {
    let in_place = |w: &String| w.starts_with("-i") || w.starts_with("--in-place");
    match program {
        // Task news, on its way to the daemon.
        "capi" => true,
        "sed" | "awk" => !words.iter().any(in_place),
        _ => {
            READERS.contains(&program)
                || HARMLESS.contains(&program)
                || words.iter().all(|w| assigns(w))
        }
    }
}

/// `NAME=…`
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

fn add(line: &mut String, words: &[String]) {
    if !line.is_empty() {
        line.push_str(" && ");
    }
    let quoted = words.iter().map(|w| {
        if w.contains(char::is_whitespace) {
            format!("'{w}'")
        } else {
            w.clone()
        }
    });
    line.push_str(&quoted.collect::<Vec<_>>().join(" "));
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
        checks: String::new(),
        again: None,
    };
    let mut once_more = again::Line::default();
    // Whether a check ran; one that repairs; something in the background.
    let (mut checked, mut repaired, mut behind) = (false, false, false);
    // The check's output went to a file, and nothing has read one since.
    let mut unread = false;
    // Something after the check may have changed files.
    let mut written = false;
    // The `cd`s and settings so far, which hold for a later check too, and the paths in the settings.
    let (mut way, mut set) = (String::new(), Vec::new());
    let (parts, grouped) = commands(line)?;
    for Part { op, words } in parts {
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
        written |= checked && writes && !op.starts_with('|');
        let second = kept.get(1).map_or("", String::as_str);
        if only_reads(program, &kept) || (program == "git" && LOOKS.contains(&second)) {
            out.edits |= writes && !checked;
            // `echo "exit=$?"` tells how it went, too.
            let tells = !writes && kept.iter().any(|w| w.contains("$?"));
            unread &= !(tells || matches!(program, "tail" | "head" | "cat" | "grep" | "sed"));
            continue;
        }
        if checked && program == "git" && COMMITS.contains(&second) {
            continue;
        }
        if program == "cd" {
            // `cd` alone goes home, `cd -` back.
            if kept.len() != 2 || second.starts_with(['~', '-']) || second.contains(UNKNOWN) {
                return None;
            }
            dir = from(&dir, second);
            once_more.way(&kept);
            out.places.push(dir.clone());
            add(&mut out.checks, &kept);
            add(&mut way, &kept);
            continue;
        }
        // `./gradlew`, `node_modules/.bin/vitest` are checks where they match as one. The first
        // word decides: `foo '; make test'` runs no test.
        let check = is_check(&kept.join(" ").replace([';', '&', '|', '(', '\n'], "_"));
        let tool = TOOLS.contains(&program);
        if !check && !tool && !SETUP.contains(&program) {
            written |= checked;
            out.edits |= !checked;
            continue;
        }
        let repair = check && repairs(&kept);
        if check && !repair && written {
            // The checks before that saw other files than this one, which is the one that counts.
            out = Where {
                places: [vec![dir.clone()], set.clone()].concat(),
                edits: true,
                sure: op != "||",
                checks: way.clone(),
                again: None,
            };
            once_more.forget_checks();
            (written, unread) = (false, false);
        }
        // `export PYTEST_ADDOPTS='-k one'`: told without it, one test would read as all of them.
        if check || !tool {
            add(&mut out.checks, &kept);
        }
        if !check && !tool {
            add(&mut way, &kept);
            once_more.way(&kept);
        }
        if check && !repair {
            once_more.check(&kept);
        }
        // Without edits a tool or a formatter shows as a change between before and after.
        written |= checked && (repair || !check && tool);
        out.edits |= !checked && (check && !repair && repaired || !check && writes);
        checked |= check && !repair;
        unread |= check && writes;
        repaired |= repair;
        for path in kept.iter().flat_map(|w| paths(w)) {
            if path.starts_with('~') || path.contains(UNKNOWN) {
                return None;
            }
            let place = from(&dir, path);
            if !check && !tool {
                set.push(place.clone());
            }
            out.places.push(place);
        }
    }
    out.sure &= !grouped;
    out.again = once_more.told();
    let told = out.sure || !unread;
    // What the line left is what the check saw only if nothing wrote after it.
    let known = !out.edits || !(behind || written);
    ((checked || repaired) && told && known).then_some(out)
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
            "cd /w/app && npm ci && make test > /tmp/out.txt 2>&1; echo \"exit $?\"; tail /tmp/out.txt",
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
            "python3 - <<'PY'\nx = 1\nPY\nmake test && git add -A && git commit -qm x",
            "git add -A && git commit -m \"$(cat <<'EOF'\nfix: it's $x\n\nBy: a\nEOF\n)\" && make test 2>&1 | tail -5",
            "sed -i s/a/b/ a && make test && git commit -am \"$(cat <<'EOF'\nm\nEOF\n)\" && capi task log t --text 'see /tmp/x'",
            "sed -i s/a/b/ a && make test > /tmp/o; sed -n 1,9p /tmp/o",
            "pytest tests/test_a.py | tail -3; cat > t.py <<'E'\nx\nE\nmake test 2>&1 | tail -5",
            "make quick-test && sed -i s/a/b/ a && make test",
            "cd app && make lint; cd /copy && make test; cd /w; python3 fix.py; make test",
            "# first\nperl -pi -e 1 a.pl # it's needed\nmake lint && make test",
            "sed -i s/a/b/ a.py && make test > /tmp/out.txt 2>&1; tail -5 /tmp/out.txt",
        ] {
            assert!(inside(line), "{line}: {:?}", go(line));
            assert!(go(line).unwrap().edits, "{line}");
        }
    }

    /// The calls of real workers and verifiers (Sonnet, 12/24), nearly none of which was recorded.
    #[test]
    fn what_agents_really_write_counts() {
        const EDIT: &str = "python3 - <<'EOF'\ndef sub(f, a, b):\n    return \"$x\"\nEOF\n";
        for line in [
            "git diff --stat; make quick 2>&1 | tail -5; make test 2>&1 | tail -8",
            "python3 --version; make test 2>&1 | tail -15; git status --short",
            "PYTHONDONTWRITEBYTECODE=1 python3 \"$TMPDIR/repro.py\"; make test 2>&1 | tail -15; git diff --stat; git status --short",
            "git add README.md a/server.py && git commit -q --no-edit && git status --short && make test 2>&1 | tail -8; git status --short",
            "python3 $TMPDIR/r.py && git diff refs/remotes/origin/main -- a.py | sed -n '/do_GET\\|day.csv/,+14p'; grep -rnE '^(<<<<<<<|=======|>>>>>>>)' README.md; sed -n 9,28p README.md; make test 2>&1 | tail -6",
        ] {
            let line = format!("{EDIT}{line}");
            let at = go(&line);
            assert!(inside(&line) && at.unwrap().edits, "{line}");
        }
        let line = "T=b_59; capi browser evidence $T --note 'at 390px'; git commit -q -m \"Keep it on one\" -m \"\\\"Court 1\\\" broke; it's fine\" a.html; make test 2>&1 | tail -5; git status --short";
        assert!(inside(line));
        for line in [
            "cat Makefile && git diff 3e04808 -- a.py && out=$(mktemp) && (make test >\"$out\" 2>&1; echo \"exit=$?\" >>\"$out\") ; tail -n 30 \"$out\"; echo LOG=$out",
            "out=$(mktemp) && echo \"$out\" && make test > \"$out\" 2>&1; echo \"exit $?\"; tail -n 15 \"$out\"",
            "grep -n X a/*.py | head; out=$(mktemp); make test > \"$out\" 2>&1; echo \"exit=$?\"; tail -n 8 \"$out\"; grep -c Traceback \"$out\"",
        ] {
            let at = go(line);
            assert!(inside(line) && !at.unwrap().edits, "{line}");
        }
        assert!(inside("make test > /tmp/o 2>&1; echo \"exit=$?\""));
        // What the verifier's brief tells it to write.
        assert!(inside(
            "out=$(mktemp); make test > \"$out\" 2>&1; echo \"exit $?\"; echo \"$out\"; tail -n 40 \"$out\""
        ));
        // Neither its exit code nor its output says how it went.
        let blind = "f=$(mktemp); cd app && make test > \"$f\" 2>&1; echo \"exit=$?\" >> \"$f\"; echo \"$f\"";
        assert_eq!(go(blind), None);
    }

    #[test]
    fn an_edit_is_left_out_of_what_is_told() {
        let line =
            "cd app && python3 - <<'PY'\nx = 1\nPY\nmake lint && pytest -k 'a or b' 2>&1 | tail -3";
        let checks = go(line).unwrap().checks;
        assert_eq!(checks, "cd app && make lint && pytest -k 'a or b'");
        let line = "cd app && pytest a.py; echo x > b.py; make test";
        assert_eq!(go(line).unwrap().checks, "cd app && make test");
        // The settings hold for the last check too, and so do the places they name.
        let line = "export PYTEST_ADDOPTS='-k one'; make lint; echo x > b.py; make test";
        let checks = go(line).unwrap().checks;
        assert_eq!(checks, "export 'PYTEST_ADDOPTS=-k one' && make test");
        assert!(!inside(
            "export PYTHONPATH=/copy; make lint; echo x > b.py; make test"
        ));
        let line = "export PYTEST_ADDOPTS='-k one' && sed -i s/a/b/ a.py && npm ci && make test";
        let checks = go(line).unwrap().checks;
        assert_eq!(checks, "export 'PYTEST_ADDOPTS=-k one' && make test");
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
            "exit 0; make test",
            "sed -i s/a/b/ a && make test && git checkout a",
            "git commit -m \"$(cat <<'EOF'\nm\nEOF\n && cd /copy)\" && make test",
            "cd \"$(cat <<E\n/copy\nE\n)\" && make test",
            "cat <<E\nmake test\nE",
            "cat <<E\nmake test",
        ] {
            assert!(!inside(line), "{line}: {:?}", go(line));
        }
        // The files before and after are compared for these.
        for line in [
            "make test && cargo fmt",
            "make test && git commit -qam x",
            "make test && python3 edit.py",
        ] {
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
            ("make lint; sed -i s/a/b/ a.py; make test", true),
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
            "D=/copy; cd $D && make test",
            "make -C \"$D\" test",
            "make test DIR=${D}",
            "echo $(cd /copy; make x) && make test",
            "f() (make test)",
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
