//! What a Gemini run may touch. No model checks a command of agy's before it runs, as Claude's auto
//! mode or Codex's review does: its sandbox stays on, and what goes beyond it is the person's to
//! decide.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::hooks::Rules;
use crate::claude_code::sandbox::fs_rules;
use crate::codex::permissions::{CACHES, users_tmp};
use crate::types::SpawnSpec;

/// What agy starts by itself from the repository, outside the sandbox: an agent that writes one of
/// these gets out with the next start. On Linux its sandbox closes only those that exist.
const STARTS_CODE: [&str; 3] = [
    ".agents/hooks.json",
    ".agents/mcp_config.json",
    ".agents/plugins",
];

/// `path` with its symbolic links followed, also when its end does not exist yet.
fn real(path: &Path) -> Option<PathBuf> {
    match path.canonicalize() {
        Ok(p) => Some(p),
        Err(_) => Some(real(path.parent()?)?.join(path.file_name()?)),
    }
}

/// The path as given and, behind a symbolic link, the real one: agy compares either.
pub(super) fn both(path: &str) -> Vec<String> {
    let real = real(Path::new(path)).map(|p| p.display().to_string());
    let mut out = vec![path.to_owned()];
    out.extend(real.filter(|r| r != path));
    out
}

/// The rules of the run, which its settings and `capi hook` both follow.
pub(super) fn rules(spec: &SpawnSpec, own_dir: &str) -> Rules {
    let mut writes = vec![spec.cwd.clone(), "/tmp".to_owned()];
    let mut closed = vec![own_dir.to_owned()];
    closed.extend(STARTS_CODE.iter().map(|f| format!("{}/{f}", spec.cwd)));
    writes.extend(spec.tmp_dir.clone());
    writes.extend(users_tmp(&std::env::temp_dir()));
    if let Some(s) = &spec.sandbox {
        let fs = fs_rules(s);
        let home = s.user_home.trim_end_matches('/');
        writes.extend(CACHES.iter().map(|c| format!("{home}/{c}")));
        writes.extend(fs.allow_write);
        writes.extend(s.tmp_dir.clone());
        closed.extend(fs.deny_write);
        closed.extend(fs.secrets);
        closed.extend(fs.secret_dirs);
    }
    let all = |paths: Vec<String>| {
        let mut out: Vec<String> = paths.iter().flat_map(|p| both(p)).collect();
        out.sort();
        out.dedup();
        out
    };
    Rules {
        deny: spec.policy.deny_rules.clone().unwrap_or_default(),
        writes: all(writes),
        closed: all(closed),
        asks: spec.policy.sandbox_escape != Some(false),
    }
}

/// `permissions` of the run's settings: agy builds its sandbox from them too.
pub(super) fn config(spec: &SpawnSpec, rules: &Rules) -> Value {
    let of = |kind: &str, paths: &[String]| -> Vec<String> {
        paths.iter().map(|p| format!("{kind}({p})")).collect()
    };
    let mut allow = of("write_file", &rules.writes);
    // Without these, commands reach neither the network nor the daemon's socket, and on Linux see
    // little outside the worktree, `capi` itself not.
    allow.extend(["read_url(*)", "read_file(/)"].map(str::to_owned));
    let mut deny = of("write_file", &rules.closed);
    if let Some(s) = &spec.sandbox {
        let fs = fs_rules(s);
        deny.extend(of("read_file", &fs.secrets));
        deny.extend(of("read_file", &fs.secret_dirs));
    }
    json!({ "allow": allow, "deny": deny })
}
