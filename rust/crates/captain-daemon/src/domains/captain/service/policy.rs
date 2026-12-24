//! What Captain's own session may do, and the drafts directory it writes to.

use std::path::{Path, PathBuf};

use captain_adapters::{PermissionMode, RunPolicy};

use crate::domains::runs::policy::DANGEROUS_BASH;
use crate::run_control::git_writes;

/// "Coordinate, don't implement" as a guard against mistakes (§11): only read tools exist, and
/// Bash runs without asking only for `capi` and a few read-only commands. dontAsk refuses the rest
/// instead of showing a dialog nobody would see. Its workspace and git directory are read-only,
/// and git writes, PR changes and the dangerous list are refused: code and PRs are a worker's.
#[must_use]
pub fn captain_policy() -> RunPolicy {
    let mut deny: Vec<String> = DANGEROUS_BASH.iter().map(|s| (*s).to_owned()).collect();
    deny.extend(git_writes());
    deny.extend(
        [
            "create", "edit", "ready", "close", "reopen", "comment", "review",
        ]
        .iter()
        .map(|c| format!("Bash(gh pr {c}*)")),
    );
    RunPolicy {
        allowed_tools: Some(owned(&["Bash", "Read", "Grep", "Glob"])),
        allow_rules: Some(owned(&[
            "Read",
            "Grep",
            "Glob",
            "Bash(capi:*)",
            "Bash(quoll:*)",
            "Bash(git status:*)",
            "Bash(git log:*)",
            "Bash(ls:*)",
        ])),
        deny_rules: Some(deny),
        permission_mode: Some(PermissionMode::DontAsk),
        read_only_cwd: Some(true),
        no_user_mcp: Some(true),
        ..RunPolicy::default()
    }
}

fn owned(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

/// Where Captain may write: drafts of long text (plan prose, comments) that capi reads from a file.
#[must_use]
pub fn drafts_dir(home: &Path) -> PathBuf {
    home.join("captain").join("drafts")
}

/// Plan prose holds code fences and `$`, which dontAsk refuses in any Bash command line (Mac mini
/// 12/17), so Captain may use the Write tool in its drafts directory only. The allow rules are
/// enough under dontAsk; under auto, edits in the workspace need no approval, so a hook refuses
/// every write outside the drafts.
pub(super) fn with_drafts(mut p: RunPolicy, dir: &Path) -> RunPolicy {
    p.writes_only_in = Some(dir.display().to_string());
    if let Some(t) = p.allowed_tools.as_mut() {
        t.push("Write".to_owned());
    }
    if let Some(r) = p.allow_rules.as_mut() {
        let d = dir.display();
        r.push(format!("Write(/{d}/**)"));
        r.push(format!("Edit(/{d}/**)"));
    }
    p
}

pub(super) fn drafts_pointer(dir: &Path) -> String {
    format!(
        "For long text (plan prose, a long comment reply), write a file in {} with the Write tool (the only place you may write) and pass it with --prose-file / --body-file; never put code fences or $ in a Bash command line.",
        dir.display()
    )
}
