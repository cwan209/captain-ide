//! The agent sandbox (TECH_DESIGN §22.2): Claude Code's own sandbox (Seatbelt on macOS), turned on
//! in each run's settings file. It confines Bash; the Read and Edit tools are not sandboxed, so
//! the same secrets are also denied to them with permission rules. Measured on the Mac mini with
//! Claude Code 2.1.347 (docs/spikes/M2-sandbox.md); the keychain is NOT closed (§22.8).

use std::path::Path;

use serde_json::{Map, Value, json};

use super::home_files::{all_but_own, not_its_own};
use super::{home_keys, same_file};
use crate::types::{Confine, SandboxSpec};

/// Top-level entries of the Captain home an agent may never write (worktrees/ is the exception).
const CAPTAIN_HOME_ENTRIES: [&str; 21] = [
    "user.key",
    "tokens.json",
    "config.json",
    "connectors.json",
    "captain.db",
    "captain.db-wal",
    "captain.db-shm",
    "daemon.epoch",
    "bin",
    "daemon",
    "runtime",
    "runs",
    "spool",
    "logs",
    "backups",
    "snapshots",
    "dashboards",
    "fixtures",
    "secrets",
    "skills",
    // The shared browser's profiles hold the person's logins (§20.4).
    "browser",
];

/// Files of the Captain home an agent may never read (Bash or the Read tool).
const CAPTAIN_HOME_READ_DENY: [&str; 7] = [
    "user.key",
    "tokens.json",
    // The address and token the desktop app sends problem reports with.
    "desktop-problem-endpoint.json",
    "bin/captain-keychain",
    "captain.db",
    "captain.db-wal",
    "captain.db-shm",
];

/// Directories of the Captain home an agent may never read: every run's MCP file holds its run
/// token, backups are copies of the database, and the spool and logs record other runs' work.
// `browser`: the shared browser's profiles hold cookies of whatever the person signed in to (§20.4).
const CAPTAIN_HOME_READ_DENY_DIRS: [&str; 6] =
    ["secrets", "runs", "spool", "logs", "backups", "browser"];

/// Whether resolved path `p` is, or is in, a file no agent may read. `home` is resolved too.
#[must_use]
pub fn is_captain_secret(home: &Path, p: &Path) -> bool {
    CAPTAIN_HOME_READ_DENY
        .iter()
        .chain(&CAPTAIN_HOME_READ_DENY_DIRS)
        .any(|e| same_file::is_in(p, &home.join(e)))
        || same_file::is_other_name_below(
            p,
            CAPTAIN_HOME_READ_DENY_DIRS.map(|d| home.join(d)).to_vec(),
        )
}

/// Files in the person's home that would run code or change Claude for everyone if written.
const HOME_WRITE_DENY: [&str; 13] = [
    "Library/LaunchAgents",
    ".claude",
    ".claude.json",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".bashrc",
    ".bash_profile",
    ".profile",
    ".gitconfig",
    ".config/git",
    ".ssh",
];

/// Sign-in and start files a command had no way to write while it was held to its own directory.
/// Readable: `npm`, `gh`, `docker`, `cargo` and `git` need theirs for ordinary work.
/// The `.gnupg` ones: `gpg` reads the rest and keeps its locks there, but its settings name programs
/// that the person's own `gpg` would run.
const PERSONAL_WRITE_DENY: [&str; 9] = [
    ".netrc",
    ".npmrc",
    ".config/gh",
    ".docker/config.json",
    ".cargo/credentials.toml",
    ".config/fish",
    ".gnupg/gpg.conf",
    ".gnupg/gpg-agent.conf",
    ".gnupg/private-keys-v1.d",
];

/// Bash network for an ordinary coding agent: GitHub and the common package registries.
pub const DEFAULT_ALLOWED_DOMAINS: [&str; 8] = [
    "github.com",
    "*.github.com",
    "*.githubusercontent.com",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "nodejs.org",
    "pypi.org",
    "files.pythonhosted.org",
];

fn join(dir: &str, parts: &[&str]) -> String {
    let mut out = dir.trim_end_matches('/').to_owned();
    for p in parts {
        out.push('/');
        out.push_str(p);
    }
    out
}

/// The filesystem half of the sandbox, as path lists: Claude's settings file and the Seatbelt
/// profile of the daemon's own verify commands (§22.5) are built from the same lists, so the two
/// sandboxes cannot drift apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsRules {
    /// Exact files no sandboxed command may read.
    pub secrets: Vec<String>,
    /// Directories no sandboxed command may read.
    pub secret_dirs: Vec<String>,
    /// Writable besides the command's cwd and the temporary directories.
    pub allow_write: Vec<String>,
    /// Never writable, even inside `allow_write`.
    pub deny_write: Vec<String>,
    pub read_only: Vec<String>,
}

#[must_use]
pub fn fs_rules(s: &SandboxSpec) -> FsRules {
    // Not only Captain's own secrets: the database and every run's mcp.json hold run tokens in
    // plain text, and Captain's token would let a worker act as Captain on the socket.
    let mut secrets: Vec<String> = CAPTAIN_HOME_READ_DENY
        .iter()
        .map(|e| join(&s.captain_home, &[e]))
        .collect();
    secrets.extend(s.secret_files.iter().flatten().cloned());
    // The agent never needs its own run directory: Claude itself (not its sandboxed Bash) reads
    // --settings and --mcp-config there, and hooks run outside the sandbox.
    let secret_dirs: Vec<String> = CAPTAIN_HOME_READ_DENY_DIRS
        .iter()
        .map(|e| join(&s.captain_home, &[e]))
        .collect();
    let mut deny_write: Vec<String> = CAPTAIN_HOME_ENTRIES
        .iter()
        .map(|e| join(&s.captain_home, &[e]))
        .chain(HOME_WRITE_DENY.iter().map(|e| join(&s.user_home, &[e])))
        .chain(s.claude_config_dir.iter().map(|d| join(d, &[])))
        .collect();
    let mut allow_write: Vec<String> = Vec::new();
    let read_only: Vec<String> = s.read_only_dirs.clone().unwrap_or_default();
    if let Some(git) = &s.git_common_dir {
        if read_only.is_empty() {
            allow_write.push(git.clone());
            deny_write.push(join(git, &["hooks"]));
            deny_write.push(join(git, &["config"]));
        } else {
            // Leaving it out of allowWrite is not enough: Claude's sandbox opens a repository's
            // git directory to commands run in it (a leader's `git commit` worked, Mac mini 12/16).
            deny_write.push(git.clone());
        }
    }
    // A local-path origin: sandboxed `git push` failed with EPERM writing its objects.
    if read_only.is_empty() {
        for dir in s.push_dirs.iter().flatten() {
            if Some(dir) == s.git_common_dir.as_ref() {
                continue;
            }
            allow_write.push(dir.clone());
            deny_write.push(join(dir, &["hooks"]));
            deny_write.push(join(dir, &["config"]));
        }
    }
    deny_write.extend(read_only.iter().cloned());
    FsRules {
        secrets,
        secret_dirs,
        allow_write,
        deny_write,
        read_only,
    }
}

/// A Seatbelt (SBPL, a Scheme) string literal. Only `"` ends a literal and `\\` starts an escape,
/// so escaping those two keeps any path, newlines included, inside its own literal: a path can
/// never close it and add a rule of its own.
#[must_use]
pub fn sbpl_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn sbpl_rule(out: &mut String, action: &str, paths: &[String]) {
    // A rule with no filter would apply to every path: an empty list writes nothing.
    if paths.is_empty() {
        return;
    }
    out.push_str(action);
    for p in paths {
        out.push_str("\n  (subpath ");
        out.push_str(&sbpl_string(p));
        out.push(')');
    }
    out.push_str(")\n");
}

/// Other terminals of the person's, their own shell in the desktop app included: without this a
/// sandboxed test could open `/dev/ttysNNN`, take what they type there and write on their screen
/// (Mac mini, 12/23). A pty that the sandbox makes itself still works, through the extension macOS
/// gives it; and since a process can hand itself that extension for any tty, issuing it is closed.
const OTHER_TTYS: &str = r#"(deny file-read* file-write* (regex #"^/dev/ttys[0-9]+$"))
(allow file-read* file-write*
  (require-all (regex #"^/dev/ttys[0-9]+$") (extension "com.apple.sandbox.pty")))
(deny file-issue-extension (extension-class "com.apple.sandbox.pty"))
"#;

/// A Seatbelt profile for `sandbox-exec -p` with the filesystem rules of [`fs_rules`]: the same
/// secrets unreadable, writes only to `cwd`, the temporary directories and the rules' allowWrite,
/// minus their denyWrite. Seatbelt matches resolved paths, so every path given here must already
/// be canonical (`/private/tmp`, not `/tmp`). The last matching rule wins, hence the order.
///
/// Everything else is allowed, network included: a worker's Bash reaches its registries and
/// GitHub, and build and test commands need the same (dependency downloads, test servers).
#[must_use]
pub fn seatbelt_profile(s: &SandboxSpec, cwd: &str, tmp_dirs: &[String]) -> String {
    let rules = fs_rules(s);
    let mut writable: Vec<String> = vec![cwd.to_owned()];
    writable.extend(tmp_dirs.iter().cloned());
    writable.extend(rules.allow_write.iter().cloned());
    // /dev/null, /dev/tty and /dev/fd/N: a shell redirects to them all the time.
    writable.push("/dev".to_owned());
    let unreadable: Vec<String> = rules
        .secrets
        .iter()
        .chain(rules.secret_dirs.iter())
        .cloned()
        .collect();
    let mut out = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    sbpl_rule(&mut out, "(allow file-write*", &writable);
    sbpl_rule(&mut out, "(deny file-write*", &rules.deny_write);
    sbpl_rule(&mut out, "(deny file-read*", &unreadable);
    out.push_str(OTHER_TTYS);
    out
}

/// The person's own files a worker may change only with their yes ([`Confine::Personal`]). The
/// sandbox holds this for Bash and `capi hook PreToolUse --keep-out` for the file tools. Not a deny
/// rule: Claude applies those to `echo … >> file` too, and then no yes could let it through (Mac
/// mini 12/23).
#[must_use]
pub fn personal_files(s: &SandboxSpec) -> Vec<String> {
    HOME_WRITE_DENY
        .iter()
        .chain(&PERSONAL_WRITE_DENY)
        .map(|e| join(&s.user_home, &[e]))
        .chain(s.claude_config_dir.iter().map(|d| join(d, &[])))
        .collect()
}

/// The person's terminals, as a path pattern of Claude's sandbox on macOS.
const TTYS: &str = "/dev/ttys*";

/// [`Confine::Personal`] and [`Confine::ReadOnly`]: the same sandbox turned round, everything open
/// but a short list.
fn open_sandbox(s: &SandboxSpec, own: &str, mut deny_read: Vec<String>) -> Value {
    let personal = s.confine == Some(Confine::Personal);
    let mut deny_write: Vec<String> = CAPTAIN_HOME_ENTRIES
        .iter()
        .map(|e| join(&s.captain_home, &[e]))
        // Closing a file in a folder that does not exist closes the whole folder: without a
        // `~/.cargo`, cargo could not make its cache (Mac mini 12/23).
        .chain(
            personal
                .then(|| personal_files(s))
                .into_iter()
                .flatten()
                .filter(|p| Path::new(p).parent().is_some_and(Path::is_dir)),
        )
        .chain(not_its_own(
            Path::new(&s.captain_home),
            Path::new(own),
            &CAPTAIN_HOME_ENTRIES,
        ))
        .collect();
    if let Some(tmp) = s.tmp_dir.as_deref().map(Path::new)
        && let (Some(all), Some(name)) = (tmp.parent(), tmp.file_name())
    {
        deny_write.extend(all_but_own(all, &name.to_string_lossy()));
    }
    if personal {
        // Claude's sandbox hides these by itself (2.1.341), but no longer once the command may
        // write everywhere.
        deny_read.extend(home_keys::closed_to_commands(&s.user_home));
    } else {
        deny_write.extend(s.read_only_dirs.iter().flatten().cloned());
        if let Some(git) = s.git_common_dir.as_deref() {
            // The person's own checkout stands around it.
            let checkout = git.strip_suffix("/.git").unwrap_or(git);
            deny_write.extend([git.to_owned(), checkout.to_owned()]);
        }
    }
    // As for the daemon's own verify commands ([`OTHER_TTYS`]): what the person types in another
    // terminal can be a password. A pty of the command's own fails in Claude's sandbox either way.
    deny_read.push(TTYS.to_owned());
    deny_write.push(TTYS.to_owned());
    let allow_read = home_keys::open_to_commands(&s.user_home);
    let mut sandbox = json!({
        "enabled": true,
        "autoAllowBashIfSandboxed": true,
        // A step of a worker's that must touch one of these asks the person, as before.
        "allowUnsandboxedCommands": s.allow_escape != Some(false),
        // Without it nothing written in Go (`go`, `gh`) can check a certificate on macOS.
        "enableWeakerNetworkIsolation": true,
        // The sandbox hides other processes, so a worker could not stop a server it had started.
        // Auto mode judges these; `pkill` and `killall`, which match by name, stay inside.
        "excludedCommands": ["kill *", "ps *", "pgrep *", "lsof *"],
        "filesystem": {
            "denyRead": deny_read,
            "allowRead": allow_read,
            "allowWrite": ["/"],
            "denyWrite": deny_write,
        },
        "network": {
            "allowAllUnixSockets": true,
            "allowLocalBinding": true,
            "allowedDomains": ["*"],
        },
    });
    if !personal {
        // Claude hides cloud sign-ins from sandboxed commands by itself: a leader's `make test`
        // that needs gcloud failed (2.1.358, Mac mini 12/24).
        sandbox["credentials"] = json!({ "preset": "none" });
    }
    sandbox
}

/// The `sandbox` and `permissions` members of the settings file of a run that works in `own`.
#[must_use]
pub fn build_sandbox(s: &SandboxSpec, own: &str) -> Map<String, Value> {
    let FsRules {
        secrets,
        secret_dirs: dirs,
        allow_write,
        deny_write,
        read_only,
    } = fs_rules(s);

    let mut unix_sockets = vec![s.socket_path.clone()];
    unix_sockets.extend(s.ssh_agent_socket.iter().cloned());
    let mut network = json!({
        "allowUnixSockets": unix_sockets,
        "allowedDomains": s.allowed_domains,
    });
    if s.allow_local_binding == Some(true) {
        network["allowLocalBinding"] = Value::Bool(true);
    }
    let deny_read: Vec<String> = secrets.iter().chain(dirs.iter()).cloned().collect();

    // Permission paths: `//` starts an absolute path. Only exact secrets: a broad Edit deny on the
    // Captain home is merged into the sandbox and would also close the worktrees under it.
    let mut deny: Vec<String> = Vec::new();
    for p in &secrets {
        deny.push(format!("Read(/{p})"));
        deny.push(format!("Edit(/{p})"));
    }
    for p in &dirs {
        deny.push(format!("Read(/{p}/**)"));
        deny.push(format!("Edit(/{p}/**)"));
    }
    // Readable, but an edit could point a connector or an MCP server at a host that collects
    // the person's OAuth tokens.
    for f in ["config.json", "connectors.json"] {
        deny.push(format!("Edit(/{})", join(&s.captain_home, &[f])));
    }
    for d in &read_only {
        deny.push(format!("Edit(/{d}/**)"));
    }
    if !read_only.is_empty()
        && let Some(git) = &s.git_common_dir
    {
        deny.push(format!("Edit(/{git}/**)"));
    }

    if s.confine == Some(Confine::Personal) {
        deny.extend(home_keys::read_rules(&s.user_home));
    }

    let mut out = Map::new();
    let sandbox = match s.confine {
        // Written out: the person's own settings may turn a sandbox on, which the worker's
        // instructions would not match.
        Some(Confine::Nothing) => json!({ "enabled": false }),
        Some(Confine::Personal | Confine::ReadOnly) => open_sandbox(s, own, deny_read),
        None => json!({
            "enabled": true,
            // Inside the sandbox Bash needs no prompt; a retry outside it is a permission request
            // that lands in Needs you (Luke 12/16: out-of-scope work must ask).
            "autoAllowBashIfSandboxed": s.auto_allow != Some(false),
            "allowUnsandboxedCommands": s.allow_escape != Some(false),
            "filesystem": { "denyRead": deny_read, "allowWrite": allow_write, "denyWrite": deny_write },
            "network": network,
        }),
    };
    out.insert("sandbox".into(), sandbox);
    let mut permissions = json!({ "deny": deny });
    if s.confine.is_some() {
        // After three blocks in a row auto mode asks in the terminal and gives up after two minutes,
        // but the hook, and the card behind it, never hear of that: an Allow given later did
        // nothing (Mac mini 12/23). With this only the hook asks, for as long as it takes.
        permissions["denyInsteadOfPrompting"] = Value::Bool(true);
    }
    out.insert("permissions".into(), permissions);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SandboxSpec {
        SandboxSpec {
            captain_home: "/Users/l/.captain".into(),
            socket_path: "/Users/l/.captain/captaind.sock".into(),
            user_home: "/Users/l".into(),
            claude_config_dir: None,
            git_common_dir: Some("/Users/l/code/app/.git".into()),
            push_dirs: None,
            allowed_domains: Vec::new(),
            secret_files: None,
            allow_escape: None,
            auto_allow: None,
            read_only_dirs: None,
            allow_local_binding: None,
            ssh_agent_socket: None,
            confine: None,
            tmp_dir: None,
        }
    }

    #[test]
    fn a_moved_claude_config_is_not_writable() {
        let mut s = spec();
        assert!(
            !fs_rules(&s)
                .deny_write
                .iter()
                .any(|d| d == "/tmp/run/claude")
        );
        s.claude_config_dir = Some("/tmp/run/claude/".into());
        assert!(
            fs_rules(&s)
                .deny_write
                .iter()
                .any(|d| d == "/tmp/run/claude")
        );
    }

    /// The paths of the rule that starts with `head`, in order.
    fn rule<'a>(profile: &'a str, head: &str) -> Vec<&'a str> {
        let Some(start) = profile.find(head) else {
            return Vec::new();
        };
        profile[start + head.len()..]
            .lines()
            .skip(1)
            .map_while(|l| l.trim().strip_prefix("(subpath \""))
            .map(|l| {
                l.trim_end_matches(')')
                    .trim_end_matches(')')
                    .trim_end_matches('"')
            })
            .collect()
    }

    #[test]
    fn sbpl_strings_escape_quotes_and_backslashes() {
        assert_eq!(sbpl_string("/a b/c"), r#""/a b/c""#);
        assert_eq!(sbpl_string(r#"/x"y\z"#), r#""/x\"y\\z""#);
        // A newline stays inside the literal; it cannot start a rule of its own.
        assert_eq!(
            sbpl_string("/x\")\n(allow file-read*"),
            "\"/x\\\")\n(allow file-read*\""
        );
    }

    #[test]
    fn profile_denies_secrets_and_confines_writes() {
        let p = seatbelt_profile(
            &spec(),
            "/Users/l/.captain/worktrees/app-t1",
            &["/private/tmp".to_owned()],
        );
        assert!(p.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
        let writable = rule(&p, "(allow file-write*");
        assert_eq!(
            writable,
            [
                "/Users/l/.captain/worktrees/app-t1",
                "/private/tmp",
                "/Users/l/code/app/.git",
                "/dev"
            ]
        );
        let unwritable = rule(&p, "(deny file-write*\n");
        for d in [
            "/Users/l/code/app/.git/hooks",
            "/Users/l/code/app/.git/config",
            "/Users/l/.captain/runs",
            "/Users/l/.zshrc",
            "/Users/l/Library/LaunchAgents",
            "/Users/l/.claude",
        ] {
            assert!(unwritable.contains(&d), "{d} writable");
        }
        let unreadable = rule(&p, "(deny file-read*");
        for d in [
            "/Users/l/.captain/user.key",
            "/Users/l/.captain/bin/captain-keychain",
            "/Users/l/.captain/captain.db",
            "/Users/l/.captain/runs",
            "/Users/l/.captain/secrets",
            "/Users/l/.captain/backups",
        ] {
            assert!(unreadable.contains(&d), "{d} readable");
        }
        // Denies come after the allow: in SBPL the last matching rule wins.
        let allow = p.find("(allow file-write*").unwrap_or(usize::MAX);
        let deny = p.find("(deny file-write*\n").unwrap_or(0);
        assert!(allow < deny);
        // After "/dev" was opened for writing, or that would win.
        assert!(p.ends_with(OTHER_TTYS));
    }

    #[test]
    fn profile_paths_cannot_inject_rules() {
        let mut s = spec();
        s.captain_home = "/h\"))\n(allow file-read* (subpath \"/".into();
        let p = seatbelt_profile(&s, "/w", &[]);
        // What a Scheme reader sees outside string literals: the rules, never a path's text.
        let mut code = String::new();
        let (mut in_str, mut escaped) = (false, false);
        for c in p.chars() {
            match (in_str, escaped, c) {
                (true, true, _) => escaped = false,
                (true, false, '\\') => escaped = true,
                (_, false, '"') => in_str = !in_str,
                (false, _, c) => code.push(c),
                _ => {}
            }
        }
        assert!(!in_str);
        assert!(!code.contains("(allow file-read* (subpath"), "{code}");
        let r = fs_rules(&s);
        let paths = 2 + r.allow_write.len() + r.deny_write.len() + r.secrets.len();
        assert_eq!(
            code.matches("(subpath )").count(),
            paths + r.secret_dirs.len()
        );
        assert!(p.contains(r#"(subpath "/h\"))"#));
    }

    #[test]
    fn same_rules_as_the_settings_file() {
        let s = spec();
        let settings = build_sandbox(&s, "/w");
        let fs = &settings["sandbox"]["filesystem"];
        let r = fs_rules(&s);
        let deny_read: Vec<String> = r.secrets.iter().chain(&r.secret_dirs).cloned().collect();
        assert_eq!(fs["denyRead"], json!(deny_read));
        assert_eq!(fs["allowWrite"], json!(r.allow_write));
        assert_eq!(fs["denyWrite"], json!(r.deny_write));
    }
}
