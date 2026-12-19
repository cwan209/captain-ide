//! The agent sandbox (TECH_DESIGN §22.2): Claude Code's own sandbox (Seatbelt on macOS), turned on
//! in each run's settings file. It confines Bash; the Read and Edit tools are not sandboxed, so
//! the same secrets are also denied to them with permission rules. Measured on the Mac mini with
//! Claude Code 2.1.347 (docs/spikes/M2-sandbox.md); the keychain is NOT closed (§22.8).

use serde_json::{Map, Value, json};

use crate::types::SandboxSpec;

/// Top-level entries of the Captain home an agent may never write (worktrees/ is the exception).
const CAPTAIN_HOME_ENTRIES: [&str; 20] = [
    "user.key",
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

/// The `sandbox` and `permissions` members of the settings file.
#[must_use]
pub fn build_sandbox(s: &SandboxSpec) -> Map<String, Value> {
    let mut secrets = vec![
        join(&s.captain_home, &["user.key"]),
        join(&s.captain_home, &["bin", "captain-keychain"]),
    ];
    secrets.extend(s.secret_files.iter().flatten().cloned());
    // The browser profiles: cookies of whatever the person signed in to (§20.4).
    let dirs = vec![
        join(&s.captain_home, &["secrets"]),
        join(&s.captain_home, &["browser"]),
    ];
    let mut deny_write: Vec<String> = CAPTAIN_HOME_ENTRIES
        .iter()
        .map(|e| join(&s.captain_home, &[e]))
        .chain(HOME_WRITE_DENY.iter().map(|e| join(&s.user_home, &[e])))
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
    deny.push(format!(
        "Edit(/{})",
        join(&s.captain_home, &["config.json"])
    ));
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
