//! The checks of an agent's line as one line that ends the way they do. 38 of the 40 test runs of a
//! website (real Claude, 12/25) were piped into `tail` or followed by a `;`, so that nobody could say
//! whether they had passed.

use super::{UNKNOWN, assigns};

#[derive(Debug, Default)]
pub(super) struct Line {
    /// The `cd`s and settings, and the checks among them.
    parts: Vec<(bool, String)>,
    unclear: bool,
}

/// As the shell reads it back. `None`: whether the shell was to fill in a pattern is lost.
fn quoted(word: &str) -> Option<String> {
    if word.contains([UNKNOWN, '*', '?', '\n']) {
        return None;
    }
    let plain = |c: char| c.is_alphanumeric() || "_-./:=,@%+".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Some(word.to_owned());
    }
    Some(format!("'{}'", word.replace('\'', r"'\''")))
}

fn line(words: &[String]) -> Option<String> {
    let mut before_program = true;
    let words = words.iter().map(|w| {
        before_program &= assigns(w);
        match w.split_once('=') {
            Some((name, value)) if before_program => Some(format!("{name}={}", quoted(value)?)),
            _ => quoted(w),
        }
    });
    Some(words.collect::<Option<Vec<_>>>()?.join(" "))
}

impl Line {
    fn push(&mut self, check: bool, words: &[String]) {
        match line(words) {
            Some(l) if check && self.parts.contains(&(true, l.clone())) => {}
            Some(l) => self.parts.push((check, l)),
            None => self.unclear = true,
        }
    }

    pub(super) fn way(&mut self, words: &[String]) {
        self.push(false, words);
    }

    pub(super) fn check(&mut self, words: &[String]) {
        self.push(true, words);
    }

    /// They looked at other files than the ones after them.
    pub(super) fn forget_checks(&mut self) {
        self.parts.retain(|(check, _)| !check);
    }

    pub(super) fn told(self) -> Option<String> {
        let last = self.parts.iter().rposition(|(check, _)| *check)?;
        let parts = self.parts.into_iter().take(last + 1).map(|(_, l)| l);
        (!self.unclear).then(|| parts.collect::<Vec<_>>().join(" && "))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::check_call::is_check;
    use super::super::places;

    fn again(line: &str) -> Option<String> {
        places(line, "/w", is_check)?.again
    }

    /// Lines of the workers of that website.
    #[test]
    fn the_checks_of_a_line_that_hid_how_they_ended() {
        for (line, want) in [
            (
                "npm run lint 2>&1 | tail -3; npm run typecheck 2>&1 | tail -2; git status --short; TZ=UTC npm test 2>&1 | tail -8",
                "npm run lint && npm run typecheck && TZ=UTC npm test",
            ),
            (
                "npx prettier --write 'app/admin/(shell)/students' && npm run lint && npm test 2>&1 | tail -6 && git add README.md && git commit -qm x",
                "npm run lint && npm test",
            ),
            (
                "cd /w/app && ls node_modules >/dev/null 2>&1 || echo none; npx vitest run 'app/(shell)/[id]/it s.test.ts' | tail -25",
                "cd /w/app && npx vitest run 'app/(shell)/[id]/it s.test.ts'",
            ),
            (
                "make quick-test && sed -i s/a/b/ a && make test | tail",
                "make test",
            ),
            (
                "npm test -- 'a b'; npm test -- 'a b'; make test",
                "npm test -- 'a b' && make test",
            ),
        ] {
            assert_eq!(again(line).as_deref(), Some(want), "{line}");
        }
    }

    #[test]
    fn a_pattern_or_a_repair_is_not_run_again() {
        assert_eq!(again("pytest tests/*_test.py | tail"), None);
        assert_eq!(again("cargo fmt | tail"), None);
    }
}
