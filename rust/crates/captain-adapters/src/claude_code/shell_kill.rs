//! Which processes a command line ends, when it does nothing else but look. An agent that stopped
//! its own web server outside the sandbox asked the person, and with nobody there its whole tree
//! stood still for 40 minutes (real Claude, 12/23). Whose processes they are is for the daemon to
//! check: a line that passes here is not allowed yet.

use super::shell_read::reads_one;
use super::shell_words::commands;

/// Empty for a line that names none, or that does anything besides.
pub(super) fn only_ends(command: &str) -> Vec<i32> {
    let mut out = Vec::new();
    for c in commands(command).unwrap_or_default() {
        let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
        let fine = match words.as_slice() {
            ["kill", args @ ..] if !c.piped => pids(args).map(|p| out.extend(p)).is_some(),
            ["sleep", n] => !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.'),
            _ => reads_one(&c),
        };
        if !fine {
            return Vec::new();
        }
    }
    out
}

/// `None` for anything but plain process ids after at most one signal: 0, 1 and negative numbers
/// mean groups or everything.
fn pids(args: &[&str]) -> Option<Vec<i32>> {
    let ids = match args {
        ["-s", signal, rest @ ..] if ends(signal) => rest,
        [flag, rest @ ..] if flag.strip_prefix('-').is_some_and(ends) => rest,
        rest => rest,
    };
    if ids.is_empty() {
        return None;
    }
    ids.iter()
        .map(|w| {
            let digits = w.chars().all(|c| c.is_ascii_digit());
            w.parse().ok().filter(|p| digits && *p > 1)
        })
        .collect()
}

fn ends(signal: &str) -> bool {
    let name = signal.strip_prefix("SIG").unwrap_or(signal);
    matches!(
        name,
        "TERM" | "INT" | "HUP" | "QUIT" | "KILL" | "15" | "2" | "1" | "3" | "9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processes_of_a_line_that_only_ends_them() {
        for (line, pids) in [
            ("kill 556", vec![556]),
            ("kill -9 556 557", vec![556, 557]),
            ("kill -s TERM 556", vec![556]),
            ("kill -SIGINT 556 2>/dev/null; sleep 0.5", vec![556]),
            ("kill 556; sleep 1; lsof -nP -iTCP:4194", vec![556]),
            ("kill 556 && echo stopped", vec![556]),
            ("kill 556; kill 557", vec![556, 557]),
        ] {
            assert_eq!(only_ends(line), pids, "{line}");
        }
    }

    #[test]
    fn anything_else_names_none() {
        for line in [
            "",
            "ps aux",
            "kill",
            "kill 0",
            "kill 1",
            "kill -1",
            "kill -9 -1",
            "kill -- -556",
            "kill -9",
            "kill +556",
            "kill %1",
            "kill $PID",
            "kill $(lsof -ti :4194)",
            "kill 556 99999999999",
            "kill 556; rm -rf x",
            "kill 556 > log",
            "kill 556 &",
            "lsof -ti :4194 | xargs kill",
            "pkill node",
            "killall node",
            "sudo kill 556",
            "/tmp/kill 556",
        ] {
            assert!(only_ends(line).is_empty(), "{line}");
        }
    }
}
