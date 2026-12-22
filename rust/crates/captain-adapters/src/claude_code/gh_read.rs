//! GitHub lookups that only read (`gh pr view`, `gh pr diff`…) need no card: a PR review asked the
//! person before every look (Luke 12/22). `gh` talks to its own host, which the sandbox stops, so
//! each look was a request to leave the sandbox.
//!
//! The command runs outside the sandbox without anyone seeing it, so this reads the whole command
//! as the shell would and knows every word of it: one plain `gh` call, a listed subcommand, listed
//! flags, and at most `head`, `tail` or `wc` on what it prints. Anything else (another command
//! chained on, a variable, a flag not listed) goes to the person as before.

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

/// Whether `command` does nothing but look something up on GitHub.
#[must_use]
pub fn only_reads(command: &str) -> bool {
    let Some(stages) = pipeline(command) else {
        return false;
    };
    let mut stages = stages.iter().map(|words| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        words
    });
    stages.next().is_some_and(|w| gh_reads(&w)) && stages.all(|w| trims(&w))
}

fn gh_reads(words: &[&str]) -> bool {
    match words {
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
                || (matches!(name, "--header" | "-H") && value.starts_with("Accept:"));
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

/// `head`, `tail` or `wc` on standard input: a file name would read that file outside the sandbox.
fn trims(words: &[&str]) -> bool {
    let number = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
    match words {
        ["head" | "tail" | "wc"] | ["wc", "-l" | "-c" | "-w"] => true,
        ["head" | "tail", "-n" | "-c", n] => number(n),
        ["head" | "tail", n] => n
            .strip_prefix('-')
            .is_some_and(|n| number(n.strip_prefix(['n', 'c']).unwrap_or(n))),
        _ => false,
    }
}

/// Characters that mean only themselves outside quotes, in bash and zsh.
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_=./,:@%+".contains(c)
}

/// The words of each command of a pipeline, or `None` when the shell would do anything besides
/// running it: expand, substitute, redirect to a file, chain, or put a command in the background.
fn pipeline(command: &str) -> Option<Vec<Vec<String>>> {
    let mut stages = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut rest = command.trim();
    while let Some(c) = rest.chars().next() {
        // Error output joined or dropped, as agents write it by habit.
        if word.is_none()
            && let Some(r) = rest
                .strip_prefix("2>&1")
                .or_else(|| rest.strip_prefix("2>/dev/null"))
        {
            if !(r.is_empty() || r.starts_with([' ', '|'])) {
                return None;
            }
            rest = r;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            ' ' | '\t' => stages.last_mut()?.extend(word.take()),
            '|' => {
                stages.last_mut()?.extend(word.take());
                // `||` and `|&` leave an empty command behind or hit the refusal below.
                if stages.last()?.is_empty() {
                    return None;
                }
                stages.push(Vec::new());
            }
            '\'' => {
                let (text, after) = rest.split_once('\'')?;
                word.get_or_insert_default().push_str(text);
                rest = after;
            }
            '"' => {
                let (text, after) = rest.split_once('"')?;
                if text.contains(['$', '`', '\\', '!']) {
                    return None;
                }
                word.get_or_insert_default().push_str(text);
                rest = after;
            }
            // zsh replaces a word that starts with `=` by a program's path.
            '=' if word.is_none() => return None,
            // `gh` fills in `{owner}` and `{repo}` itself; the shell leaves them alone.
            '{' => {
                let name = ["owner}", "repo}", "branch}"]
                    .into_iter()
                    .find(|n| rest.starts_with(n))?;
                let w = word.get_or_insert_default();
                w.push('{');
                w.push_str(name);
                rest = &rest[name.len()..];
            }
            c if plain(c) => word.get_or_insert_default().push(c),
            _ => return None,
        }
    }
    stages.last_mut()?.extend(word);
    stages.iter().all(|s| !s.is_empty()).then_some(stages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookups_need_no_card() {
        for cmd in [
            "gh pr view 12 --json title,body,files,state --comments",
            "gh pr view https://github.com/acme/app/pull/12",
            "gh pr diff 12 --repo acme/app | head -200",
            "gh pr diff 12 --name-only 2>&1 | wc -l",
            "gh pr checks 12 2>/dev/null",
            "gh pr list --search 'is:open author:@me' --limit 20",
            "gh pr view 12 --json files --jq '.files[] | select(.additions > 3) | .path'",
            "gh issue view 3 -R acme/app",
            "gh run view 99 --log-failed | tail -n 50",
            "gh run list -w ci.yml",
            "gh api repos/acme/app/pulls/12/comments --paginate",
            "gh api \"repos/acme/app/pulls?state=open&per_page=5\" -q '.[].title'",
            "gh api -X GET /repos/{owner}/{repo}/commits",
            "gh api -H 'Accept: application/vnd.github.diff' repos/acme/app/pulls/12",
        ] {
            assert!(only_reads(cmd), "{cmd}");
        }
    }

    #[test]
    fn writes_still_ask() {
        for cmd in [
            "gh pr merge 12",
            "gh pr comment 12 --body hi",
            "gh pr review 12 --approve",
            "gh pr close 12",
            "gh pr create --title view",
            "gh pr checkout 12",
            "gh run rerun 9",
            "gh run download 9",
            "gh release download v1",
            "gh auth token",
            "gh alias set view '!sh'",
            "gh pr view 12 --web",
            "gh pr view 12 -w",
            "gh pr view 12 -wc",
            "gh pr view 12 -w=true",
            "gh api -X POST repos/acme/app/issues",
            "gh api -XDELETE repos/acme/app/issues/1",
            "gh api --method=PATCH repos/acme/app/issues/1",
            "gh api repos/acme/app/issues -f title=x",
            "gh api repos/acme/app/issues --field title=x",
            "gh api repos/acme/app/issues --input body.json",
            "gh api -H 'X-HTTP-Method-Override: DELETE' repos/acme/app/issues/1",
            "gh api graphql -f query='mutation {}'",
            "gh api user/keys",
            "gh api https://evil.example/repos/a/b",
            "gh api repos/../user/keys",
            "gh api --hostname evil.example repos/a/b",
        ] {
            assert!(!only_reads(cmd), "{cmd}");
        }
    }

    #[test]
    fn nothing_else_slips_in_with_a_lookup() {
        for cmd in [
            "",
            "gh",
            "gh pr view 12; rm -rf ~",
            "gh pr view 12 && gh pr merge 12",
            "gh pr view 12 || rm x",
            "gh pr view 12 & rm x",
            "gh pr view 12\nrm -rf x",
            "gh pr view $(rm x)",
            "gh pr view `rm x`",
            "gh pr view \"$(rm x)\"",
            "gh pr view \"`rm x`\"",
            "gh pr view $HOME",
            "gh pr view 12 > ~/.zshrc",
            "gh pr view 12 2>/dev/nullx",
            "gh pr view 12 2>&1x",
            "gh pr view 12 | sh",
            "gh pr view 12 | tee out",
            "gh pr view 12 | head /etc/passwd",
            "gh pr view 12 | head -n 5 /etc/passwd",
            "gh pr view 12 | wc --files0-from=x",
            "gh pr view 12 |",
            "gh pr view 12 |& cat",
            "cat <(gh pr view 12)",
            "GH_HOST=evil.example gh pr view 12",
            "/tmp/gh pr view 12",
            "./gh pr view 12",
            "cd /tmp && gh pr view 12",
            "gh pr view {--web,12}",
            "gh pr view =ls",
            "gh pr view *",
            "gh pr view 'unclosed",
            "gh pr view 12 \\\n --web",
            "sudo gh pr view 12",
            "git status",
        ] {
            assert!(!only_reads(cmd), "{cmd}");
        }
    }
}
