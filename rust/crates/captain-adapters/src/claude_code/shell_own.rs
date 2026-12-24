//! Commands that belong to the task's own repository: its make targets, package scripts, tests and
//! builds. They need no card to leave the sandbox, Docker included (Luke 12/24, on a card for
//! `make test`: "本repo的命令不用block啊").
//!
//! This is no wall. Such a command runs code the agent may have written, so it can do whatever the
//! person can. What is kept is that a line which says itself that it reaches out of the task's
//! folder, publishes something or changes the machine still asks.

use std::path::{Component, Path, PathBuf};

use super::read_only::holds_secrets;
use super::sandbox::is_captain_secret;
use super::shell_commit::{below, commits_in, git_step, root_of};
use super::shell_read::reads_one;
use super::shell_words::{Simple, commands_with_files};

/// What `$TMPDIR` stands for while a line is taken apart: the agent's own scratch folder.
const TMP: &str = "/@tmp";

/// Parts of a target's or script's name that say it does more than build and test.
const REACHES_OUT: &[&str] = &[
    "deploy",
    "deployment",
    "publish",
    "release",
    "push",
    "upload",
    "destroy",
    "prod",
    "production",
    "apply",
    "global",
    "uninstall",
];

/// Whether `command`, run in `cwd`, only runs what belongs to the repository at `folder`, looks
/// things up and keeps its output in the task's folder or a temporary one. Also when it only looks:
/// a worker left the sandbox to read the log of its own test run (Luke 12/24: "This is annoying").
#[must_use]
pub(super) fn only_own(command: &str, cwd: &Path, folder: &Path, captain_home: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return false;
    };
    if !folder.join(".git").exists() {
        return false;
    }
    if commits_in(command, cwd).is_some_and(|repo| repo == folder) {
        return true;
    }
    let Some(steps) = steps(command, cwd) else {
        return false;
    };
    let captain_home = captain_home
        .canonicalize()
        .unwrap_or_else(|_| captain_home.to_path_buf());
    for (c, dir) in &steps {
        let place = Place {
            dir,
            folder: &folder,
            captain_home: Some(&captain_home),
        };
        if !place.inside(".") || !c.writes.iter().all(|w| place.writable(w)) {
            return false;
        }
        let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
        if !place.runs_own(&words) && !place.looks(c, &words) {
            return false;
        }
    }
    !steps.is_empty()
}

/// What "Allow for this task" counts for on a line that is no commit: the command without the
/// lookups and the log files around it, which differ every time. What is piped into a command and the
/// variables set for it stay: they say what it does and where, and a yes to `echo 'select 1' | psql`
/// was one to any SQL (12/24). `None`: nothing to leave out, or the line cannot be followed.
pub(super) fn kind_of(command: &str, cwd: &Path) -> Option<String> {
    let steps = steps(command, cwd)?;
    let mut kind = Vec::new();
    // The lookups of this pipe so far.
    let mut fed: Vec<String> = Vec::new();
    for (c, dir) in &steps {
        if !c.piped {
            fed.clear();
        }
        let place = Place {
            dir,
            folder: cwd,
            captain_home: None,
        };
        let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
        if !c.writes.iter().all(|w| place.writable(w)) {
            return None;
        }
        if place.looks(c, &words) && words.first() != Some(&"export") {
            fed.push(words.join("\0"));
            continue;
        }
        kind.append(&mut fed);
        let mut key = dir.display().to_string();
        for w in docker_kind(&words, &place).unwrap_or(words) {
            key.push('\0');
            key.push_str(w);
        }
        kind.push(key);
    }
    (!kind.is_empty()).then(|| kind.join("\0\0"))
}

/// `docker run`, `docker build` and the like whatever their arguments, as long as those open
/// nothing of the Mac to the container.
fn docker_kind<'a>(words: &[&'a str], place: &Place) -> Option<Vec<&'a str>> {
    let kind = match words {
        ["docker" | "podman", verb, ..]
            if matches!(
                *verb,
                "build" | "create" | "pull" | "run" | "start" | "stop" | "exec"
            ) =>
        {
            words.get(..2)?
        }
        _ => return None,
    };
    let opens = [
        "--privileged",
        "--pid",
        "--net",
        "--ipc",
        "--uts",
        "--userns",
        "--cap-add",
        "--device",
        "--security-opt",
        "--volumes-from",
        "--env-file",
    ];
    let rest = words.get(2..)?;
    (rest
        .iter()
        .all(|w| !opens.iter().any(|o| w.starts_with(o)) && place.names_only_inside(w)))
    .then(|| kind.to_vec())
}

/// The commands of a line, each with the directory it runs in.
fn steps(command: &str, cwd: &Path) -> Option<Vec<(Simple, PathBuf)>> {
    let mut dir = cwd.to_path_buf();
    let mut out = Vec::new();
    for c in commands_with_files(&filled_in(command)?)? {
        if let [cd, to] = c.words.as_slice()
            && cd == "cd"
        {
            dir = below(&dir, to)?;
        } else {
            out.push((c, dir.clone()));
        }
    }
    Some(out)
}

/// `line` with the variables agents write around a test run filled in; `None` when it already
/// holds what they are filled in with.
fn filled_in(line: &str) -> Option<String> {
    if line.contains(TMP) {
        return None;
    }
    let home = std::env::var("HOME").ok().filter(|h| h.starts_with('/'))?;
    let mut out = line
        .replace("${PIPESTATUS[0]}", "0")
        .replace("$?", "0")
        .replace("$(pwd)", ".")
        .replace("${PWD}", ".")
        .replace("${TMPDIR}", TMP)
        .replace("${HOME}", &home);
    for (name, value) in [("$TMPDIR", TMP), ("$HOME", home.as_str()), ("$PWD", ".")] {
        let mut parts = out.split(name);
        let mut next = parts.next()?.to_owned();
        for p in parts {
            let longer = p.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            next.push_str(if longer { name } else { value });
            next.push_str(p);
        }
        out = next;
    }
    Some(out)
}

struct Place<'a> {
    dir: &'a Path,
    folder: &'a Path,
    /// With it, files elsewhere may be read; `None`: only the task's.
    captain_home: Option<&'a Path>,
}

impl Place<'_> {
    /// Where `to` really is, through every symlink on the way; the part that is not there yet is
    /// taken as written.
    fn real(&self, to: &str) -> Option<PathBuf> {
        let to = self.dir.join(to);
        if to.components().any(|c| c == Component::ParentDir) {
            return to.canonicalize().ok();
        }
        let there = to.ancestors().find(|a| a.symlink_metadata().is_ok())?;
        let rest = to.strip_prefix(there).ok()?;
        let there = there.canonicalize().ok()?;
        // Joined with nothing it would end in a slash, and no file does.
        Some(if rest.as_os_str().is_empty() {
            there
        } else {
            there.join(rest)
        })
    }

    fn inside(&self, to: &str) -> bool {
        !to.starts_with('~') && self.real(to).is_some_and(|p| p.starts_with(self.folder))
    }

    fn writable(&self, to: &str) -> bool {
        let up = Path::new(to)
            .components()
            .any(|c| c == Component::ParentDir);
        let tmp = |p: &Path| {
            [
                "/tmp",
                "/private/tmp",
                "/var/folders",
                "/private/var/folders",
            ]
            .iter()
            .any(|t| p.starts_with(t))
        };
        self.inside(to)
            || to == "/dev/null"
            || (!up && Path::new(to).starts_with(TMP))
            || (!up && self.real(to).is_some_and(|p| tmp(&p)))
    }

    /// No path in `word`, also as the value of an option or in a list, is outside the task's
    /// folder and the temporary ones.
    fn names_only_inside(&self, word: &str) -> bool {
        // `./data:/data` mounts a folder of the task's; what it is called in the container is free.
        let word = match word.split_once(':') {
            Some((from, _)) if from.starts_with("./") => from,
            _ => word,
        };
        let attached = word
            .strip_prefix('-')
            .filter(|w| !w.starts_with('-'))
            .and_then(|w| w.get(1..));
        let pieces = word.split(['=', ':', ',']).chain(attached);
        pieces.into_iter().all(|p| {
            let path = p.starts_with(['/', '~'])
                || Path::new(p).components().any(|c| c == Component::ParentDir);
            !path || self.writable(p)
        }) && (self.dir.join(word).symlink_metadata().is_err() || self.writable(word))
    }

    /// What a sandboxed command may read anyway: any file but the ones that hold secrets. Not a
    /// folder elsewhere, which may have such files in it.
    fn readable(&self, word: &str) -> bool {
        self.names_only_inside(word)
            || self.captain_home.is_some_and(|home| {
                word.starts_with('/')
                    && self.real(word).is_some_and(|p| {
                        p.is_file()
                            && !holds_secrets(&p.to_string_lossy())
                            && !is_captain_secret(home, &p)
                    })
            })
    }

    /// A `NAME=value` of a command. Those that say where a test finds Docker or a sign-in may name
    /// a file of the person's: tests that need one are the repository's own too (Luke 12/24).
    fn variable(&self, set: &str) -> bool {
        let finds = [
            "DOCKER_HOST=",
            "GOOGLE_APPLICATION_CREDENTIALS=",
            "KUBECONFIG=",
            "AWS_CONFIG_FILE=",
            "AWS_SHARED_CREDENTIALS_FILE=",
            "NPM_CONFIG_USERCONFIG=",
        ];
        finds.iter().any(|f| set.starts_with(f)) || self.names_only_inside(set)
    }

    /// A command that only shows something: a lookup, or a file of the task's.
    fn looks(&self, c: &Simple, words: &[&str]) -> bool {
        if reads_one(c) {
            return true;
        }
        match words {
            [
                "cat" | "head" | "tail" | "wc" | "grep" | "egrep" | "diff" | "file" | "test" | "[",
                args @ ..,
            ] => args.iter().all(|w| self.readable(w)),
            ["sed", "-n", lines, files @ ..] => {
                prints_lines(lines) && files.iter().all(|w| self.readable(w))
            }
            ["tee", files @ ..] => files.iter().all(|f| *f == "-a" || self.writable(f)),
            ["export", sets @ ..] => sets.iter().all(|s| sets_variable(s) && self.variable(s)),
            ["mkdir", "-p", dirs @ ..] => dirs.iter().all(|d| self.writable(d)),
            ["git", args @ ..] => {
                root_of(self.dir).is_some_and(|r| r == self.folder)
                    && git_step(args) == Some(false)
                    && args.iter().all(|w| self.names_only_inside(w))
            }
            ["set", "-o", "pipefail"] | ["set", "-e" | "-eo" | "-euo", ..] | ["sleep", _] => true,
            _ => false,
        }
    }

    fn runs_own(&self, words: &[&str]) -> bool {
        // Variables for this one command, and what only times it.
        let mut words = words;
        loop {
            words = match words {
                [set, rest @ ..] if sets_variable(set) => {
                    if !self.variable(set) {
                        return false;
                    }
                    rest
                }
                ["time" | "env" | "nohup", rest @ ..] | ["timeout" | "gtimeout", _, rest @ ..] => {
                    rest
                }
                _ => break,
            };
        }
        let Some((name, args)) = words.split_first() else {
            return false;
        };
        args.iter()
            .all(|w| self.names_only_inside(w) && !reaches_out(w))
            && self.is_own(name, args)
    }

    fn is_own(&self, name: &str, args: &[&str]) -> bool {
        let verb = args.first().copied().unwrap_or("");
        let has = |bad: &[&str]| args.iter().any(|a| bad.contains(a));
        match name {
            // `make install` puts files into the system.
            "make" | "gmake" | "just" | "task" => !args
                .iter()
                .any(|a| a.starts_with("--ev") || *a == "install"),
            "npm" | "pnpm" | "yarn" if verb == "exec" => args
                .iter()
                .skip(1)
                .find(|a| **a != "--")
                .is_some_and(|a| self.installed(a)),
            "npm" | "pnpm" | "yarn" | "bun" => {
                !has(&["-g"]) && (package_script(verb) || (args.is_empty() && name != "npm"))
            }
            "go" => match verb {
                "test" | "build" | "vet" | "generate" | "fmt" | "mod" | "tool" | "list" => true,
                "run" => !args.iter().any(|a| a.contains('@')),
                _ => false,
            },
            "cargo" => matches!(
                verb,
                "test" | "build" | "check" | "clippy" | "fmt" | "run" | "bench" | "nextest" | "doc"
            ),
            "npx" | "bunx" => self.installed(verb),
            "swift" | "dotnet" | "bazel" | "bazelisk" | "deno" | "mix" | "flutter" => {
                matches!(verb, "test" | "build" | "run")
            }
            "pytest" | "tox" | "nox" | "rspec" | "ctest" | "golangci-lint" | "gotestsum"
            | "ginkgo" | "jest" | "vitest" | "ruff" | "mypy" | "eslint" | "tsc" | "mvn"
            | "gradle" | "rake" => true,
            "uv" | "poetry" | "pipenv" | "bundle"
                if matches!(verb, "run" | "exec") && args.len() > 1 =>
            {
                self.is_own(
                    args.get(1).copied().unwrap_or(""),
                    args.get(2..).unwrap_or(&[]),
                )
            }
            "python" | "python3" if verb == "-m" => {
                matches!(args.get(1), Some(&("pytest" | "unittest" | "tox")))
            }
            "bash" | "sh" | "zsh" | "python" | "python3" | "node" | "ruby" => {
                !verb.starts_with('-') && self.script(verb)
            }
            "docker" | "podman" => match verb {
                "compose" => compose_own(args.get(1..).unwrap_or(&[])),
                "build" => true,
                "buildx" => args.get(1) == Some(&"build"),
                _ => false,
            },
            "docker-compose" => compose_own(args),
            _ => name.contains('/') && self.script(name),
        }
    }

    /// A program of the repository's own packages, not one `npx` would fetch.
    fn installed(&self, name: &str) -> bool {
        !name.contains('/')
            && self
                .dir
                .ancestors()
                .take_while(|d| d.starts_with(self.folder))
                .any(|d| d.join("node_modules/.bin").join(name).exists())
    }

    fn script(&self, path: &str) -> bool {
        self.inside(path) && self.dir.join(path).is_file()
    }
}

/// A script of the package, or its dependencies as its lock file has them.
fn package_script(verb: &str) -> bool {
    matches!(
        verb.split(':').next(),
        Some(
            "run"
                | "run-script"
                | "test"
                | "t"
                | "ci"
                | "install"
                | "i"
                | "build"
                | "lint"
                | "typecheck"
                | "check"
                | "format"
                | "start"
                | "dev"
                | "verify"
        )
    )
}

/// Without the options that throw away what the person's containers keep.
fn compose_own(args: &[&str]) -> bool {
    let verb = args
        .iter()
        .enumerate()
        .find(|(i, a)| {
            let value = i.checked_sub(1).and_then(|p| args.get(p));
            !a.starts_with('-') && !matches!(value, Some(&("-f" | "--file" | "-p" | "--profile")))
        })
        .map(|(_, a)| *a);
    let known = matches!(
        verb,
        Some(
            "up" | "down"
                | "build"
                | "start"
                | "stop"
                | "restart"
                | "pull"
                | "run"
                | "exec"
                | "config"
        )
    );
    known
        && !args.iter().any(|a| {
            matches!(*a, "--volumes" | "--privileged" | "--rmi")
                || (verb == Some("down") && a.starts_with("-v"))
        })
}

/// `12,40p`, `$p` or `/from/,/to/p`: a script of `sed` that only prints.
fn prints_lines(script: &str) -> bool {
    script.strip_suffix('p').is_some_and(|which| {
        which.split(',').all(|at| {
            let word = at.strip_prefix('/').and_then(|w| w.strip_suffix('/'));
            at == "$"
                || (!at.is_empty() && at.chars().all(|c| c.is_ascii_digit()))
                || word.is_some_and(|w| !w.is_empty() && !w.contains(['/', '\\', '\n']))
        })
    })
}

fn sets_variable(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn reaches_out(word: &str) -> bool {
    word.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| REACHES_OUT.contains(&part))
}

#[cfg(test)]
mod tests;
