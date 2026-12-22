//! Commands that only look need no card when they ask to leave the sandbox (Luke 12/22: "All the
//! read access should be allowed").
//!
//! Such a command runs outside the sandbox without anyone seeing it, so every word of it must be
//! known. Two kinds are left out on purpose and still ask. Commands that print a file (`cat`,
//! `grep` with a path): inside the sandbox they read everything but Captain's own keys, so outside
//! it those keys are all they could add, and a symlink would hide one. And `git`: it runs programs
//! named in the configuration of whatever directory it is in, which the agent can write.

use captain_protocol::reads::plain_url;

use super::gh_read::gh_reads;
use super::shell_words::commands;

/// Whether `command` does nothing but look something up.
#[must_use]
pub fn only_reads(command: &str) -> bool {
    commands(command).is_some_and(|list| {
        list.iter().all(|c| {
            let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
            if c.piped {
                filters(&words)
            } else {
                looks(&words)
            }
        })
    })
}

/// `-abc` with each letter in `letters` (digits too: `-20`).
fn short(w: &str, letters: &str) -> bool {
    w.strip_prefix('-').is_some_and(|f| {
        !f.is_empty() && f.chars().all(|c| c.is_ascii_digit() || letters.contains(c))
    })
}

fn number(w: &str) -> bool {
    !w.is_empty() && w.chars().all(|c| c.is_ascii_digit())
}

fn flag(w: &str) -> bool {
    w.starts_with('-')
}

fn looks(words: &[&str]) -> bool {
    let Some((name, args)) = words.split_first() else {
        return false;
    };
    let mut all = args.iter();
    match *name {
        "gh" => gh_reads(words),
        "curl" => curl_reads(args),
        "ps" => ps_reads(args),
        "docker" => docker_reads(args),
        "kubectl" => kubectl_reads(args),
        "aws" => aws_reads(args),
        "find" => find_reads(args),
        // They print names and sizes, whatever the flags.
        "ls" | "stat" | "pgrep" | "which" | "echo" | "true" | "uname" | "sw_vers" | "uptime"
        | "whoami" | "id" | "pwd" => true,
        "cd" => args.len() == 1 && !flag(args[0]),
        // GNU's `--files0-from` and `-X` print lines of a file in their errors.
        "du" => all.all(|w| {
            !flag(w) || short(w, "achHkLlmPsx") || w.starts_with("--max-depth=") || *w == "--si"
        }),
        "df" => all.all(|w| !flag(w) || short(w, "aghHiklmPT")),
        "vm_stat" | "nproc" | "arch" | "hostname" => args.is_empty(),
        // Any other argument sets the clock.
        "date" => all.all(|w| *w == "-u" || w.starts_with('+')),
        "sysctl" => {
            !args.is_empty()
                && all.all(|w| matches!(*w, "-n" | "-a") || !(flag(w) || w.contains('=')))
        }
        "lsof" => all.all(|w| {
            short(w, "nPtal")
                || number(w)
                || *w == "-p"
                || w.starts_with("-i")
                || w.starts_with("-sTCP:")
        }),
        _ => false,
    }
}

/// Filters on what a lookup prints. A file name would read that file outside the sandbox.
fn filters(words: &[&str]) -> bool {
    let Some((name, args)) = words.split_first() else {
        return false;
    };
    match (*name, args) {
        ("head" | "tail" | "wc" | "sort" | "uniq" | "cat", []) | ("tr", _) => true,
        ("head" | "tail", ["-n" | "-c", n]) => number(n),
        ("head" | "tail", [n]) => short(n, "nc"),
        ("wc", [f]) => short(f, "lcwm"),
        ("uniq", [f]) => short(f, "cdui"),
        ("sort", _) => {
            let key = |w: &str| {
                !w.is_empty()
                    && w.chars()
                        .all(|c| c.is_ascii_digit() || ",.nrhb".contains(c))
            };
            let mut args = args.iter();
            while let Some(a) = args.next() {
                if *a == "-k" {
                    if !args.next().is_some_and(|w| key(w)) {
                        return false;
                    }
                } else if !(short(a, "nrhubf") || a.strip_prefix("-k").is_some_and(key)) {
                    return false;
                }
            }
            true
        }
        ("grep" | "egrep", [flags @ .., pattern]) => {
            flags.iter().all(|f| short(f, "ivEFncowxABC")) && !flag(pattern)
        }
        ("cut", _) => {
            !args.is_empty()
                && args.iter().all(|a| {
                    a.starts_with("-d") || a.starts_with("-f") || a.starts_with("-c") || is_field(a)
                })
        }
        ("jq", [flags @ .., filter]) => flags.iter().all(|f| short(f, "rcsMS")) && !flag(filter),
        ("awk", [program] | ["-F", _, program]) => prints_fields(program),
        _ => false,
    }
}

/// `cut`'s separate values: a delimiter of one sign, or a list of fields.
fn is_field(w: &str) -> bool {
    (w.chars().count() == 1 && w != "-")
        || w.chars().all(|c| c.is_ascii_digit() || ",-".contains(c)) && !flag(w)
}

/// `{print $1, "x"}`: awk can also run commands and write files, but not without one of the signs
/// left out here.
fn prints_fields(program: &str) -> bool {
    program.trim().starts_with("{print")
        && program
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " ${},\"-_.:".contains(c))
}

/// A GET of a page that is not on this computer. No `-w` or `-o`: they can write a file.
fn curl_reads(args: &[&str]) -> bool {
    const PLAIN: &[&str] = &[
        "--silent",
        "--show-error",
        "--location",
        "--fail",
        "--head",
        "--include",
        "--compressed",
    ];
    const HEADERS: &[&str] = &["accept:", "accept-language:", "user-agent:"];
    let mut urls = 0;
    let mut args = args.iter();
    while let Some(a) = args.next() {
        let ok = match *a {
            "-m" | "--max-time" | "--connect-timeout" | "--retry" => {
                args.next().is_some_and(|n| number(n))
            }
            "-X" | "--request" => matches!(args.next(), Some(&"GET" | &"HEAD")),
            "-H" | "--header" => args.next().is_some_and(|h| {
                let h = h.to_ascii_lowercase();
                HEADERS.iter().any(|p| h.starts_with(p))
            }),
            "-o" => args.next() == Some(&"/dev/null"),
            a if PLAIN.contains(&a) => true,
            a if flag(a) => a[1..].chars().all(|c| "sSfLIi".contains(c)) && a.len() > 1,
            url => {
                urls += 1;
                plain_url(url) && elsewhere(url)
            }
        };
        if !ok {
            return false;
        }
    }
    urls > 0
}

/// The address names another computer. A GET to a service on this one can start things (a
/// browser's debugging port), and numbers can be written in ways that hide where they lead.
fn elsewhere(url: &str) -> bool {
    let host = url
        .split_once("://")
        .and_then(|(_, r)| r.split(['/', '?', '#', ':']).next())
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let top = host.rsplit('.').next().unwrap_or("");
    host.contains('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
        && top.starts_with(|c: char| c.is_ascii_alphabetic())
        && top != "localhost"
}

/// Not `ps e` or `ps -E`: they print the environment of other processes, tokens included.
fn ps_reads(args: &[&str]) -> bool {
    let mut args = args.iter();
    while let Some(a) = args.next() {
        let columns = |v: &str| !v.is_empty() && !v.contains("env") && !flag(v);
        let ok = match a.strip_prefix('-') {
            Some(f) if f.ends_with(['o', 'O', 'p', 'u', 'U']) => {
                f[..f.len() - 1]
                    .chars()
                    .all(|c| "AaefjlMmrSTvwxcC".contains(c))
                    && args.next().is_some_and(|v| columns(v))
            }
            Some(f) => !f.is_empty() && f.chars().all(|c| "AaefjlMmrSTvwxcC".contains(c)),
            None => a.chars().all(|c| "auxwrjlmv".contains(c)),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Not `inspect`: it prints a container's environment, where passwords are kept.
fn docker_reads(args: &[&str]) -> bool {
    matches!(
        args,
        [
            "ps" | "images" | "version" | "info" | "logs" | "top" | "port",
            ..
        ] | ["system", "df", ..]
            | ["container" | "image" | "volume" | "network", "ls", ..]
    ) || (args.first() == Some(&"stats") && args.contains(&"--no-stream"))
}

/// Not secrets, and not flags that name a file or another server.
fn kubectl_reads(args: &[&str]) -> bool {
    let verb = matches!(
        args,
        [
            "get" | "describe" | "logs" | "top" | "version" | "cluster-info" | "api-resources",
            ..
        ] | ["config", "current-context" | "get-contexts"]
            | ["rollout", "status" | "history", ..]
    );
    let output = |v: &str| {
        matches!(v, "json" | "yaml" | "wide" | "name")
            || v.starts_with("jsonpath=")
            || v.starts_with("custom-columns=")
    };
    let mut previous = "";
    verb && args.iter().all(|w| {
        let ok = match previous {
            "-o" | "--output" => output(w),
            _ if !flag(w) => !w.to_ascii_lowercase().contains("secret"),
            _ => {
                let (name, value) = w.split_once('=').map_or((*w, None), |(n, v)| (n, Some(v)));
                matches!(
                    name,
                    "-n" | "--namespace"
                        | "-A"
                        | "--all-namespaces"
                        | "-l"
                        | "--selector"
                        | "-c"
                        | "--container"
                        | "--context"
                        | "--tail"
                        | "--since"
                        | "--previous"
                        | "-p"
                        | "--sort-by"
                        | "--show-labels"
                        | "--no-headers"
                        | "--field-selector"
                        | "--all-containers"
                        | "--client"
                        | "-o"
                ) || (name == "--output" && value.is_none_or(output))
                    || w.strip_prefix("-o").is_some_and(output)
            }
        };
        previous = w;
        ok
    })
}

/// `describe-…` and `list-…` of any service, and the few others that only look. A `get-…` can hand
/// over a password or write a file.
fn aws_reads(args: &[&str]) -> bool {
    let verb = match args {
        ["s3", "ls", ..]
        | ["sts", "get-caller-identity", ..]
        | ["logs", "tail" | "filter-log-events", ..] => true,
        [service, action, ..] => {
            !flag(service) && (action.starts_with("describe-") || action.starts_with("list-"))
        }
        _ => false,
    };
    // Another server would be sent signed requests; `file://` reads a file into one.
    verb && args.iter().all(|w| {
        !["--endpoint", "--cli-", "--ca-", "--no-verify", "--debug"]
            .iter()
            .any(|f| w.starts_with(f))
            && (!w.contains("://") || w.starts_with("s3://"))
    })
}

/// Listed tests only: `find` also deletes, runs programs and writes files.
fn find_reads(args: &[&str]) -> bool {
    const TESTS: &[&str] = &[
        "-name",
        "-iname",
        "-path",
        "-ipath",
        "-type",
        "-size",
        "-mtime",
        "-mmin",
        "-atime",
        "-maxdepth",
        "-mindepth",
        "-empty",
        "-print",
        "-print0",
        "-prune",
        "-ls",
        "-not",
        "-o",
        "-a",
        "-x",
        "-xdev",
        "-user",
    ];
    // A value may start with `-` only as a number: `-mtime -7`.
    args.iter()
        .all(|w| !flag(w) || TESTS.contains(w) || w[1..].starts_with(|c: char| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests;
