//! GitHub lookups that only read (`gh pr view`, `gh pr diff`…) need no card: a PR review asked the
//! person before every look (Luke 12/22). `gh` talks to its own host, which the sandbox stops, so
//! each look was a request to leave the sandbox.
//!
//! `shell_read` has read the command as the shell would; this knows every word of the `gh` call: a
//! listed subcommand and listed flags. Anything else goes to the person.

use super::jq_read;

/// Subcommands that only read.
const READS: &[(&str, &[&str])] = &[
    ("pr", &["view", "diff", "checks", "list", "status"]),
    ("issue", &["view", "list", "status"]),
    ("run", &["view", "list"]),
    ("release", &["view", "list"]),
    ("repo", &["view"]),
];

/// Flags of those subcommands that choose what is read or how it prints. Not here: `--web` (opens
/// a browser). A flag's value needs no check of its own; one that starts with `-` is not listed.
const FLAGS: &[&str] = &[
    "--json",
    "--jq",
    "-q",
    "--template",
    "-t",
    "--repo",
    "-R",
    "--comments",
    "-c",
    "--limit",
    "-L",
    "--state",
    "-s",
    "--author",
    "-A",
    "--assignee",
    "-a",
    "--label",
    "-l",
    "--base",
    "-B",
    "--head",
    "-H",
    "--search",
    "-S",
    "--draft",
    "-d",
    "--milestone",
    "-m",
    "--patch",
    "--name-only",
    "--color",
    "--exclude",
    "-e",
    "--required",
    "--watch",
    "--fail-fast",
    "--interval",
    "-i",
    "--log",
    "--log-failed",
    "--job",
    "-j",
    "--attempt",
    "--verbose",
    "-v",
    "--exit-status",
    "--branch",
    "-b",
    "--workflow",
    "-w",
    "--event",
    "--user",
    "-u",
    "--commit",
    "--created",
    "--status",
    "--all",
    "--app",
    "--conflict-status",
];

/// `gh api` flags without a value. It sends GET unless a method or a field says otherwise, so
/// `-f`, `-F` and `--input` are not here.
const API_FLAGS: &[&str] = &["--paginate", "--slurp", "--include", "-i"];
const API_VALUE_FLAGS: &[&str] = &["--jq", "-q", "--template", "-t"];

/// The jq program of every `--jq` only reshapes what `gh` fetched.
fn reshapes(words: &[&str]) -> bool {
    words.iter().enumerate().all(|(i, w)| {
        let program = match w.split_once('=') {
            Some(("--jq" | "-q", p)) => Some(p),
            _ if matches!(*w, "--jq" | "-q") => words.get(i + 1).copied(),
            _ => return true,
        };
        program.is_some_and(jq_read::only_reshapes)
    })
}

/// Whether these words are a `gh` call that only reads.
pub(super) fn gh_reads(words: &[&str]) -> bool {
    reshapes(words)
        && match words {
            ["gh", "api", rest @ ..] => api_reads(rest),
            ["gh", group, verb, rest @ ..] => {
                // `-w` is `--workflow` for `gh run list` and `--web` for the others.
                let listed = |w: &str| {
                    let name = w.split('=').next().unwrap_or(w);
                    FLAGS.contains(&name) && (name != "-w" || (*group, *verb) == ("run", "list"))
                };
                READS
                    .iter()
                    .any(|(g, verbs)| g == group && verbs.contains(verb))
                    && rest.iter().all(|w| !w.starts_with('-') || listed(w))
            }
            _ => false,
        }
}

/// A GET of something under `repos/`, on the host `gh` is signed in to.
fn api_reads(words: &[&str]) -> bool {
    let mut endpoint = None;
    let mut words = words.iter();
    while let Some(w) = words.next() {
        let (name, value) = w.split_once('=').map_or((*w, None), |(n, v)| (n, Some(v)));
        if API_FLAGS.contains(w) {
            continue;
        }
        if w.starts_with('-') {
            let Some(value) = value.or_else(|| words.next().copied()) else {
                return false;
            };
            let ok = API_VALUE_FLAGS.contains(&name)
                || (matches!(name, "--method" | "-X") && value == "GET")
                || (matches!(name, "--header" | "-H")
                    && value.starts_with("Accept:")
                    && !value.contains(char::is_control));
            if !ok {
                return false;
            }
        } else if endpoint.replace(*w).is_some() {
            return false;
        }
    }
    endpoint.is_some_and(|e| {
        e.trim_start_matches('/').starts_with("repos/") && !e.contains("..") && !e.contains("://")
    })
}
