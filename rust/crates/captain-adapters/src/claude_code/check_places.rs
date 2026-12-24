//! Where a check runs. One that passed in a copy of the repository, or while the work was stashed,
//! says nothing about the task's files. What a shell line does cannot be known in general, so this
//! knows the plain forms; anything else is no proof, and the verifier runs the check itself.

use std::path::{Component, Path, PathBuf};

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

/// The commands of a shell line, in words without their quotes. `None`: it holds something whose
/// effect is not known, such as a variable or a subshell.
fn commands(line: &str) -> Option<Vec<Vec<String>>> {
    let mut all = vec![Vec::new()];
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
            ';' | '|' | '&' | '\n' => {
                all.last_mut()?.extend(word.take());
                all.push(Vec::new());
            }
            c if c.is_whitespace() => all.last_mut()?.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    all.last_mut()?.extend(word);
    all.retain(|words| !words.is_empty());
    quote.is_none().then_some(all)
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

/// Every path a line with a check goes to or names, from `cwd`. `None`: what it checks is not known.
/// `is_check` tells one of its commands from another.
pub(super) fn places(
    line: &str,
    cwd: &str,
    is_check: impl Fn(&str) -> bool,
) -> Option<Vec<PathBuf>> {
    let mut dir = PathBuf::from(cwd);
    let mut out = vec![dir.clone()];
    for mut words in commands(line)? {
        let mut kept = Vec::new();
        let mut skip = false;
        for word in words.drain(..) {
            if std::mem::take(&mut skip) {
                continue;
            }
            match redirect(&word) {
                Some(next) => skip = next,
                None => kept.push(word),
            }
        }
        let Some(program) = kept.first().map(String::as_str) else {
            continue;
        };
        let second = kept.get(1).map_or("", String::as_str);
        if READERS.contains(&program) || (program == "git" && LOOKS.contains(&second)) {
            continue;
        }
        if program == "cd" {
            // `cd` alone goes home, `cd -` back.
            if kept.len() != 2 || second.starts_with(['~', '-']) {
                return None;
            }
            dir = from(&dir, second);
            out.push(dir.clone());
            continue;
        }
        // `./gradlew`, `node_modules/.bin/vitest` are checks where they match as one.
        let known = HARMLESS.contains(&program) || TOOLS.contains(&program);
        // Its first word decides: `foo '; make test'` runs no test.
        let own = kept.join(" ").replace([';', '&', '|', '(', '\n'], "_");
        if !known && !is_check(&own) {
            return None;
        }
        for path in kept.iter().flat_map(|w| paths(w)) {
            if path.starts_with('~') {
                return None;
            }
            out.push(from(&dir, path));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::check_call::is_check;
    use super::*;

    fn go(line: &str) -> Option<Vec<PathBuf>> {
        places(line, "/w", is_check)
    }

    fn inside(line: &str) -> bool {
        go(line).is_some_and(|all| all.iter().all(|p| p.starts_with("/w")))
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
            "git checkout main -- src && make test",
            "git -C /copy status && make test",
            "! make test",
            "(cd /copy; make test)",
            "bash run.sh && make test",
            "pushd /copy && make test",
            "sh -c 'cd /copy; make test'",
            "make test 'unclosed",
        ] {
            assert!(!inside(line), "{line}: {:?}", go(line));
        }
    }
}
