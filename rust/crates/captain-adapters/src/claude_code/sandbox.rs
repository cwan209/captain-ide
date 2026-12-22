//! The agent sandbox (TECH_DESIGN §22.2): Claude Code's own sandbox (Seatbelt on macOS), turned on
//! in each run's settings file. It confines Bash; the Read and Edit tools are not sandboxed, so
//! the same secrets are also denied to them with permission rules. Measured on the Mac mini with
//! Claude Code 2.1.347 (docs/spikes/M2-sandbox.md); the keychain is NOT closed (§22.8).

use std::path::Path;

use serde_json::{Map, Value, json};

use super::same_file;
use crate::types::SandboxSpec;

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

/// Files that tell an agent working in a folder what to do or run.
const LINKED_WRITE_DENY: [&str; 4] = [".claude", ".mcp.json", "CLAUDE.md", "CLAUDE.local.md"];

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
    allow_write.extend(s.extra_write.iter().flatten().cloned());
    for dir in s.linked_dirs.iter().flatten() {
        allow_write.push(dir.clone());
        deny_write.extend(LINKED_WRITE_DENY.map(|f| join(dir, &[f])));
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
    out
}

/// The `sandbox` and `permissions` members of the settings file.
#[must_use]
pub fn build_sandbox(s: &SandboxSpec) -> Map<String, Value> {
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

    let mut out = Map::new();
    out.insert(
        "sandbox".into(),
        json!({
            "enabled": true,
            // Inside the sandbox Bash needs no prompt; a retry outside it is a permission request
            // that lands in Needs you (Luke 12/16: out-of-scope work must ask).
            "autoAllowBashIfSandboxed": s.auto_allow != Some(false),
            "allowUnsandboxedCommands": s.allow_escape != Some(false),
            "filesystem": { "denyRead": deny_read, "allowWrite": allow_write, "denyWrite": deny_write },
            "network": network,
        }),
    );
    out.insert("permissions".into(), json!({ "deny": deny }));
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
            extra_write: None,
            linked_dirs: None,
            allowed_domains: Vec::new(),
            secret_files: None,
            allow_escape: None,
            auto_allow: None,
            read_only_dirs: None,
            allow_local_binding: None,
            ssh_agent_socket: None,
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
        assert!(!code.contains("(allow file-read*"), "{code}");
        let r = fs_rules(&s);
        let paths = 2 + r.allow_write.len() + r.deny_write.len() + r.secrets.len();
        assert_eq!(
            code.matches("(subpath )").count(),
            paths + r.secret_dirs.len()
        );
        assert!(p.contains(r#"(subpath "/h\"))"#));
    }

    #[test]
    fn caches_are_writable_also_for_a_run_that_changes_nothing_else() {
        let mut s = spec();
        s.read_only_dirs = Some(vec!["/w".into()]);
        s.extra_write = Some(vec!["/Users/l/go/pkg/mod".into()]);
        assert_eq!(fs_rules(&s).allow_write, ["/Users/l/go/pkg/mod"]);
    }

    #[test]
    fn a_linked_folder_is_writable_but_not_what_an_agent_there_obeys() {
        let mut s = spec();
        s.linked_dirs = Some(vec!["/ws/Artifacts/r-0a1b2c3d".into()]);
        let r = fs_rules(&s);
        assert!(
            r.allow_write
                .iter()
                .any(|d| d == "/ws/Artifacts/r-0a1b2c3d")
        );
        for f in [".claude", ".mcp.json", "CLAUDE.md"] {
            let f = format!("/ws/Artifacts/r-0a1b2c3d/{f}");
            assert!(r.deny_write.contains(&f), "{f}");
        }
    }

    #[test]
    fn same_rules_as_the_settings_file() {
        let s = spec();
        let settings = build_sandbox(&s);
        let fs = &settings["sandbox"]["filesystem"];
        let r = fs_rules(&s);
        let deny_read: Vec<String> = r.secrets.iter().chain(&r.secret_dirs).cloned().collect();
        assert_eq!(fs["denyRead"], json!(deny_read));
        assert_eq!(fs["allowWrite"], json!(r.allow_write));
        assert_eq!(fs["denyWrite"], json!(r.deny_write));
    }
}
