//! A verdict in words, the same on every page: the protocol's `pass` / `partial` / `fail` stood in
//! capitals in the Chinese UI, and a result the person accepted read as one that passed (12/22).

use super::asks::verdict::check_line;
use crate::{t, tf};

/// What the daemon writes before the findings of a result the person took as it is
/// (`verify/service/answers.rs`, keep the two in step).
const ACCEPTED: &str = "Accepted as is by the person. The check had found:";

/// What the daemon writes before the tests that finished a subtask (`verify/service/by_tests.rs`).
pub const TESTS_PASSED: &str = "tests passed: ";

/// `通过 6/6`, `部分通过 5/6`, `没过 1/3`.
#[must_use]
pub fn words(result: &str, passed: Option<u32>, total: Option<u32>) -> String {
    let word = match result {
        _ if accepted(result, passed, total) => t!("按现状接受", "Accepted as is"),
        "pass" => t!("通过", "Passed"),
        "partial" => t!("部分通过", "Partly passed"),
        "fail" => t!("没过", "Failed"),
        other => other,
    };
    match (passed, total) {
        (Some(p), Some(n)) => format!("{word} {p}/{n}"),
        _ => word.to_owned(),
    }
}

/// Accepting is recorded as a pass that keeps the check's own score, and no check passes with a
/// criterion missing.
#[must_use]
pub fn accepted(result: &str, passed: Option<u32>, total: Option<u32>) -> bool {
    result == "pass" && matches!((passed, total), (Some(p), Some(n)) if p < n)
}

/// A verdict's summary; the daemon's English line over an accepted one is said in our words.
#[must_use]
pub fn summary(s: &str) -> String {
    let s = &signs(s.trim());
    s.strip_prefix(ACCEPTED).map_or_else(
        || s.to_owned(),
        |found| {
            let found = found.trim();
            tf!(
                "你按现状接受了。当时的检查写着：\n{found}",
                "You accepted it as is. The check had said:\n{found}"
            )
        },
    )
}

/// The verifier's report form in our signs: `- [pass] x` is `✓ x`, `Details:` is a word of the
/// form, and "all N criteria hold" its fixed sentence (`verify/service/findings.rs`).
fn signs(s: &str) -> String {
    let line = |l: &str| {
        if let Some(c) = check_line(l) {
            return format!("{} {}", c.mark.sign().0, c.text);
        }
        if let Some(rest) = l.strip_prefix("Details:") {
            return format!("{}{rest}", t!("依据：", "Details:"));
        }
        let all = l
            .strip_prefix("all ")
            .and_then(|r| r.trim_end_matches('.').strip_suffix(" criteria hold"))
            .filter(|n| n.parse::<u32>().is_ok());
        all.map_or_else(
            || l.to_owned(),
            |n| tf!("{n} 条完成条件都满足", "all {n} criteria hold"),
        )
    };
    s.lines().map(line).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accepted_result_does_not_read_as_passed() {
        assert_eq!(words("pass", Some(6), Some(6)), "通过 6/6");
        assert_eq!(words("pass", Some(5), Some(6)), "按现状接受 5/6");
        assert_eq!(words("partial", Some(5), Some(6)), "部分通过 5/6");
        assert_eq!(words("fail", None, None), "没过");
        assert!(summary(&format!("{ACCEPTED}\nno tests ran")).starts_with("你按现状接受了"));
        assert_eq!(summary(" fine \n"), "fine");
        assert_eq!(
            summary("- [pass] a\n- [fail] b: c\n\nDetails: ran it"),
            "✓ a\n✗ b: c\n\n依据： ran it"
        );
    }

    #[test]
    fn the_daemon_still_writes_the_line_we_read() {
        let src = include_str!("../../../captain-daemon/src/domains/verify/service/answers.rs");
        assert!(src.contains(ACCEPTED));
    }
}
