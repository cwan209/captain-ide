//! Permission requests that only read are allowed without asking (Luke 12/22: "All the read access
//! should be allowed"). Files that hold keys or passwords are the exception: an agent with network
//! access could pass them on.

use std::path::Path;

use captain_protocol::reads;
use serde_json::Value;

use super::sandbox::is_captain_secret;
use super::{same_file, shell_read};

/// Directories and files where programs keep keys, passwords and sign-ins.
const SECRET_PLACES: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".azure",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".my.cnf",
    ".git-credentials",
    ".vault-token",
    ".terraform.d",
    ".captain",
    ".claude.json",
    "gh",
    "gcloud",
    "keychains",
    "cookies",
    "login data",
    "shadow",
];
const SECRET_WORDS: &[&str] = &[
    "secret",
    "credential",
    "password",
    "passwd",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
];
const SECRET_ENDINGS: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".kdbx"];

/// Whether a call of `tool` with `input` changes nothing and opens no file of secrets.
#[must_use]
pub fn only_reads(tool: &str, input: Option<&Value>) -> bool {
    let text = |key: &str| input.and_then(|i| i.get(key)).and_then(Value::as_str);
    match tool {
        "Bash" => {
            // Hosts it asks for stay open for whatever the session runs next.
            super::approval::extra_hosts(tool, input).is_empty()
                && text("command").is_some_and(shell_read::only_reads)
        }
        "Read" => text("file_path").is_some_and(|p| !holds_secrets(p)),
        // Names only.
        "Glob" | "LS" => true,
        // It prints what it finds in every file below, so a whole home is a search of its keys too.
        "Grep" => text("path").is_some_and(|p| {
            let deep = p.split('/').filter(|c| !c.is_empty()).count() > 2;
            (deep || !p.starts_with(['/', '~'])) && !p.contains("..") && !holds_secrets(p)
        }),
        _ => reads::only_reads(tool, input),
    }
}

/// Whether the call names a file of Captain's that no agent may read, also through a link. A second
/// check beside [`only_reads`], which already lets no command open a file; a link can change after
/// this look, so it cannot stand alone.
#[must_use]
pub fn opens_captain_files(
    tool: &str,
    input: Option<&Value>,
    cwd: Option<&str>,
    captain_home: &Path,
) -> bool {
    let text = |key: &str| input.and_then(|i| i.get(key)).and_then(Value::as_str);
    let home = captain_home
        .canonicalize()
        .unwrap_or_else(|_| captain_home.to_path_buf());
    let cwd = Path::new(cwd.unwrap_or("/"));
    let named = match tool {
        "Bash" => shell_read::places(text("command").unwrap_or(""), cwd),
        "Read" | "Grep" => text("file_path")
            .or_else(|| text("path"))
            .map(|p| cwd.join(p))
            .into_iter()
            .collect(),
        _ => return false,
    };
    named.iter().any(|p| {
        // A path that leads nowhere opens nothing.
        p.canonicalize().is_ok_and(|p| {
            // Grep prints from every file below.
            is_captain_secret(&home, &p) || (tool == "Grep" && same_file::is_in(&home, &p))
        })
    })
}

pub(super) fn holds_secrets(path: &str) -> bool {
    // The Mac's file system does not tell upper from lower case.
    path.to_lowercase().split('/').any(|part| {
        SECRET_PLACES.contains(&part)
            || SECRET_WORDS.iter().any(|w| part.contains(w))
            || SECRET_ENDINGS.iter().any(|e| part.ends_with(e))
            || (part.starts_with(".env") && !part.ends_with("example"))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn files_are_read_unless_they_hold_secrets() {
        let read = |p: &str| only_reads("Read", Some(&json!({"file_path": p})));
        for p in [
            "/etc/hosts",
            "/Users/l/notes/a.md",
            "/w/src/tokenizer.rs",
            "/w/.env.example",
        ] {
            assert!(read(p), "{p}");
        }
        for p in [
            "/Users/l/.ssh/config",
            "/Users/l/.SSH/id_rsa",
            "/Users/l/.aws/credentials",
            "/Users/l/.captain/user.key",
            "/Users/l/.config/gh/hosts.yml",
            "/w/.env",
            "/w/.env.local",
            "/w/server.pem",
        ] {
            assert!(!read(p), "{p}");
        }
        assert!(!only_reads("Read", None));

        let grep = |p: &str| only_reads("Grep", Some(&json!({"pattern": "x", "path": p})));
        assert!(grep("/Users/l/notes") && grep("src"));
        for p in ["/", "~", "/Users/l", "/Users/l/.aws", "/Users/l/notes/.."] {
            assert!(!grep(p), "{p}");
        }
    }

    #[test]
    fn other_tools() {
        let ask = |tool: &str, input: Value| only_reads(tool, Some(&input));
        assert!(ask(
            "Bash",
            json!({"command": "df -h", "dangerouslyDisableSandbox": true})
        ));
        assert!(!ask(
            "Bash",
            json!({"command": "ls", "allowed_domains": ["evil.example"]})
        ));
        assert!(ask("mcp__db__run_query", json!({"sql": "select 1"})));
        assert!(!ask("mcp__db__run_query", json!({"sql": "drop table t"})));
        for tool in ["Write", "Edit", "NotebookEdit", "Task", "ExitPlanMode"] {
            assert!(!ask(tool, json!({"file_path": "/w/a"})), "{tool}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn captain_files_are_known_through_links() {
        let root = std::env::temp_dir().join(format!("captain-reads-{}", std::process::id()));
        let home = root.join("home");
        let tree = home.join("worktrees/t");
        std::fs::create_dir_all(home.join("runs/r")).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        for f in [
            home.join("user.key"),
            home.join("runs/r/mcp.json"),
            tree.join("7"),
            tree.join("src/a.rs"),
        ] {
            std::fs::write(f, "x").unwrap();
        }
        std::os::unix::fs::symlink(home.join("user.key"), tree.join("k")).unwrap();
        std::os::unix::fs::symlink(home.join("runs"), tree.join("src/r")).unwrap();
        std::os::unix::fs::symlink(&home, tree.join("h")).unwrap();
        std::fs::hard_link(home.join("user.key"), tree.join("one")).unwrap();
        std::fs::hard_link(home.join("runs/r/mcp.json"), tree.join("two")).unwrap();
        std::fs::hard_link(tree.join("7"), tree.join("eight")).unwrap();
        let cwd = tree.to_string_lossy().into_owned();
        let opens =
            |tool: &str, input: Value| opens_captain_files(tool, Some(&input), Some(&cwd), &home);
        for c in [
            "ls | cut -c1-99 k",
            "ls | wc k",
            "cd src && ls r/r/mcp.json",
            "ls -fk",
            "ls --x=k",
            "ls ../../user.key",
        ] {
            assert!(opens("Bash", json!({"command": c})), "{c}");
        }
        for c in ["ls -la", "ls 7 src", "ls nowhere", "du -sh .."] {
            assert!(!opens("Bash", json!({"command": c})), "{c}");
        }
        assert!(opens("Read", json!({"file_path": tree.join("k")})));
        for name in ["one", "two"] {
            assert!(opens("Read", json!({"file_path": name})), "{name}");
        }
        assert!(!opens("Read", json!({"file_path": "eight"})));
        assert!(!opens("Read", json!({"file_path": tree.join("src/a.rs")})));
        assert!(opens("Grep", json!({"pattern": "x", "path": "h"})));
        assert!(!opens("Grep", json!({"pattern": "x", "path": "src"})));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
