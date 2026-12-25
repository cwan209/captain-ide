//! Test runners that ended well and ran no test: they were only asked what there is, or a filter
//! matched nothing. `cargo test a_name_misspelt` and `go test` without a test file exit with 0, and a
//! subtask was finished on that (exploratory test 12/25).

use std::sync::LazyLock;

use regex::Regex;

type Pattern = LazyLock<Option<Regex>>;

/// Asked to list, to build or to explain itself.
static ONLY_ASKS: Pattern = LazyLock::new(|| {
    Regex::new(
        r"(?:^|\s)(?:--no-run|--collect-only|--co|--list|--listTests|--list-tests|-list(?:\s|=)|--version|--help|--dry-run|-DskipTests|-Dmaven\.test\.skip)(?:[\s=]|$)",
    )
    .ok()
});
/// How many tests ran, as the runners sum it up: cargo, nextest, node, mocha, rspec, Swift, pytest,
/// vitest and jest, .NET.
static COUNTED: Pattern = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)^test result: \w+\. (\d+) passed; (\d+) failed|^\s*Summary \[.*?\]\s+(\d+) tests? run|",
        r"^(?:#|ℹ) tests (\d+)$|^\s*(\d+) passing\b|^(\d+) examples?,|\bExecuted (\d+) tests?\b|",
        r"^=+ .*?\b(\d+) passed|^\s*Tests:?\s.*?\b(\d+) passed|\bPassed:\s+(\d+)",
    ))
    .ok()
});
static NONE_FOUND: Pattern = LazyLock::new(|| {
    Regex::new(r"(?mi)^\W*(?:No tests? (?:files? )?(?:were )?(?:found|to run|ran)|no tests ran)\b")
        .ok()
});
/// `go test`, a line for each package.
static GO_NONE: Pattern =
    LazyLock::new(|| Regex::new(r"(?m)\[no test files\]|\[no tests to run\]").ok());
static GO_RAN: Pattern = LazyLock::new(|| {
    Regex::new(r"(?m)^ok\s+\S+\s+(?:\(cached\)|[\d.]+s)(?:\s+coverage:.*)?$").ok()
});

/// Whether `command`, that ended well and printed `output`, shows by either that no test ran.
/// Where neither tells, it is taken for a run.
#[must_use]
pub fn ran_no_tests(command: &str, output: &str) -> bool {
    let has = |p: &Pattern, text: &str| p.as_ref().is_some_and(|r| r.is_match(text));
    if has(&ONLY_ASKS, command) {
        return true;
    }
    let mut counts = COUNTED
        .iter()
        .flat_map(|r| r.captures_iter(output))
        .map(|c| {
            let numbers = c.iter().skip(1).flatten();
            numbers.filter_map(|n| n.as_str().parse::<u64>().ok()).sum()
        })
        .peekable();
    if counts.peek().is_some() {
        return counts.all(|n: u64| n == 0);
    }
    !has(&GO_RAN, output) && (has(&GO_NONE, output) || has(&NONE_FOUND, output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_that_only_lists_or_builds_ran_none() {
        for command in [
            "cargo test --no-run",
            "cd a && pytest --collect-only -q",
            "npx playwright test --list",
            "cargo test -- --list",
            "npx vitest --version",
            "mvn verify -DskipTests",
        ] {
            assert!(ran_no_tests(command, "whatever"), "{command}");
        }
        for command in ["npm test", "pytest -k list", "cargo test list_of_kits"] {
            assert!(!ran_no_tests(command, "whatever"), "{command}");
        }
    }

    #[test]
    fn what_the_runners_print_when_there_was_nothing_to_run() {
        let cargo = |n: u8| {
            format!(
                "running {n} tests\n\ntest result: ok. {n} passed; 0 failed; 0 ignored; 0 measured; 41 filtered out; finished in 0.00s\n"
            )
        };
        for output in [
            &*cargo(0),
            &format!("{}{}", cargo(0), cargo(0)),
            "?   \tacme.dev/app\t[no test files]\n",
            "ok  \tacme.dev/app\t0.003s [no tests to run]\n",
            "No tests found, exiting with code 0\n",
            "\nNo test files found, exiting with code 0\n",
            "ℹ tests 0\nℹ pass 0\n",
            "\n  0 passing (2ms)\n",
            "0 examples, 0 failures\n",
            "\t Executed 0 tests, with 0 failures (0 unexpected) in 0.000 seconds\n",
        ] {
            assert!(ran_no_tests("t", output), "{output}");
        }
        for output in [
            // The tests written in the docs come last, and there are seldom any.
            &*format!("{}{}", cargo(12), cargo(0)),
            "?   \tacme.dev/app\t[no test files]\nok  \tacme.dev/app/kits\t0.012s\n",
            "ok  \tacme.dev/app/kits\t(cached)\n",
            "      Tests  3 passed | 6 skipped (9)\n",
            "Tests:       1 skipped, 10 passed, 11 total\n",
            "===== 4 passed, 1 warning in 0.12s =====\n",
            "ℹ tests 10\nℹ pass 10\n",
            "  10 passing (2ms)\n",
            "test result: ok. 10 passed; 0 failed; 0 ignored\n",
            "",
            "ok\n",
        ] {
            assert!(!ran_no_tests("t", output), "{output}");
        }
    }
}
