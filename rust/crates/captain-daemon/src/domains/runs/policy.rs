//! Per-role tool rules every agent run gets (TS `domains/runs/policy.ts`).

use captain_adapters::{Confine, PermissionMode, RunPolicy};
use captain_core::RunRole;

use crate::run_control::git_writes;

/// Bash an agent may never run, whatever else it is allowed (Luke 12/16: allow by default inside
/// the sandbox, deny only what is dangerous). The sandbox is the real boundary for files and
/// network; this list covers what it does not: rewriting or deleting shared history, merging,
/// skipping hooks, the keychain (Seatbelt leaves it open, §22.8), and taking the daemon down.
/// Claude Code checks each part of a compound command, so `curl … | sh` is stopped at `sh`.
pub const DANGEROUS_BASH: &[&str] = &[
    "Bash(*--no-verify*)",
    "Bash(git commit -n *)",
    "Bash(git commit * -n *)",
    "Bash(git commit * -n)",
    "Bash(git push *--force*)",
    "Bash(git push -f*)",
    "Bash(git push * -f*)",
    "Bash(git push *+*)",
    "Bash(git push *--delete*)",
    "Bash(git push * -d *)",
    "Bash(git push *--mirror*)",
    "Bash(git push *--all*)",
    // Any refspec (`:branch` deletes it, `HEAD:main` writes main). Not `*:*`: Claude Code reads a
    // trailing `:*` as its old prefix form and the rule never matched (#147).
    "Bash(git push *:**)",
    // A trial variant's branch (§21.2) stays local whoever tries to push it.
    "Bash(git push *-try-*)",
    "Bash(git push * main)",
    "Bash(git push * master)",
    "Bash(gh pr merge*)",
    "Bash(gh repo delete*)",
    "Bash(gh repo edit*)",
    "Bash(gh release delete*)",
    "Bash(gh secret *)",
    "Bash(gh auth *)",
    "Bash(gh api *DELETE*)",
    "Bash(sudo *)",
    "Bash(su *)",
    "Bash(sh)",
    "Bash(bash)",
    "Bash(zsh)",
    "Bash(sh -s*)",
    "Bash(bash -s*)",
    "Bash(rm -rf /)",
    // Exact, never `/*` or `~*`: in a rule `*` matches the rest of any path, so those refused every
    // cleanup of a cache without asking (Mac mini 12/22). The sandbox stops such a delete, and
    // outside it the person sees the whole command on a card first.
    "Bash(rm -rf ~)",
    "Bash(rm -rf ~/)",
    "Bash(rm -rf $HOME)",
    "Bash(rm -rf $HOME/)",
    "Bash(security *)",
    "Bash(launchctl *)",
    "Bash(crontab *)",
    "Bash(osascript *)",
    "Bash(capi daemon *)",
    "Bash(quoll daemon *)",
    "Bash(capi uninstall*)",
    "Bash(quoll uninstall*)",
    "Bash(capi self-update*)",
    "Bash(quoll self-update*)",
    "Bash(capi upgrade*)",
    "Bash(quoll upgrade*)",
];

/// The part of [`DANGEROUS_BASH`] that is about how work lands, not about what is safe to run: only
/// Captain merges, and a task's work leaves on its own branch. It holds without a sandbox too.
const LANDING_BASH: &[&str] = &[
    "Bash(git push *--mirror*)",
    "Bash(git push *--all*)",
    "Bash(git push *:**)",
    "Bash(git push *-try-*)",
    "Bash(git push * main)",
    "Bash(git push * master)",
    "Bash(gh pr merge*)",
    "Bash(capi daemon *)",
    "Bash(quoll daemon *)",
    "Bash(capi uninstall*)",
    "Bash(quoll uninstall*)",
    "Bash(capi self-update*)",
    "Bash(quoll self-update*)",
    "Bash(capi upgrade*)",
    "Bash(quoll upgrade*)",
];

/// Every role but Captain: Bash runs without asking, except [`DANGEROUS_BASH`].
const OPEN_BASH_ALLOW: &[&str] = &["Bash", "Read", "Grep", "Glob"];

/// What a verifier is started for. Without the blanket `Bash` only auto mode judged it, and it once
/// refused the verdict: the check then ran a second time from the start (Mac mini, 12/25). The
/// daemon takes a verdict only from the run that was asked for it. A rule covers one part of a
/// line: with `| head -5` behind it the verdict went to auto mode all the same, and was refused
/// again (12/25). Both only print what `Read` may read anyway.
const VERDICT_BASH: &[&str] = &[
    "Bash(capi verdict record *)",
    "Bash(quoll verdict record *)",
    "Bash(head -*)",
    "Bash(tail -*)",
];

/// A verifier wanted to stop its server with `pkill -f "next-server"`: that ends the person's own
/// too (Mac mini, 12/25). Auto mode judged it right that time.
const BY_NAME: &[&str] = &["Bash(pkill *)", "Bash(killall *)"];

/// The tools a worker starts with. Claude Code's default set also carries cron, artifacts,
/// workflows, plugin and connector search and the like: about 27k tokens a session that a worker
/// never uses (bench 12/21: 41.5k first-turn tokens, 14.7k with only the file tools). Subagents
/// (`Task`) and background commands (`Monitor`, `TaskStop`) stay; `Skill` and `ToolSearch`, which bring
/// the person's skills and MCP tools, are added by `agent_setup` when those are on.
pub const WORKER_TOOLS: &[&str] = &[
    "Bash",
    "Read",
    "Edit",
    "Write",
    "Glob",
    "Grep",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
    "Task",
    "Monitor",
    "TaskStop",
];

const EDIT_TOOLS: &[&str] = &["Edit", "Write", "NotebookEdit"];

/// A worker's worktree and branch are the task's: the daemon merges and attaches by that branch.
/// A worker that followed Luke's global CLAUDE.md made a worktree of its own, out of the task's
/// sight (Mac mini, PR 120 round 2), so workers and verifiers may not. The stash is one for all
/// worktrees: `git stash` with nothing to put there, then `pop`, took the person's own out of it.
pub const STAY_ON_TASK_BRANCH: &[&str] = &[
    "Bash(git worktree *)",
    "Bash(git switch *)",
    "Bash(git checkout -b*)",
    "Bash(git checkout -B*)",
    "Bash(git checkout --orphan*)",
    "Bash(git stash)",
    "Bash(git stash *)",
];

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// The role's own rules merged with the run's: a caller's policy adds to a worker's or verifier's,
/// never drops the deny list. A leader's lock (no Edit or Write, read-only worktree, dontAsk) wins
/// over whatever the caller passed (Luke 12/16: "lock it").
#[must_use]
pub fn with_role_rules(role: RunRole, policy: Option<RunPolicy>) -> RunPolicy {
    let mut p = policy.unwrap_or_default();
    match role {
        RunRole::Leader => {
            let mut deny = owned(DANGEROUS_BASH);
            deny.extend(git_writes());
            deny.extend(p.deny_rules.take().unwrap_or_default());
            p.allowed_tools = Some(owned(OPEN_BASH_ALLOW));
            p.allow_rules = Some(owned(OPEN_BASH_ALLOW));
            p.deny_rules = Some(deny);
            p.permission_mode = Some(PermissionMode::DontAsk);
            p.sandbox_escape = Some(false);
            p.read_only_cwd = Some(true);
        }
        RunRole::Worker | RunRole::Verifier => {
            let mut allow = owned(OPEN_BASH_ALLOW);
            allow.extend(p.allow_rules.take().unwrap_or_default());
            let mut deny = owned(DANGEROUS_BASH);
            deny.extend(owned(STAY_ON_TASK_BRANCH));
            deny.extend(p.deny_rules.take().unwrap_or_default());
            if role == RunRole::Worker && p.allowed_tools.is_none() {
                p.allowed_tools = Some(owned(WORKER_TOOLS));
            }
            p.sandbox_escape = Some(role == RunRole::Worker);
            // A verifier never asks, whoever starts it: only the daemon's own passed dontAsk, so
            // one started with `capi run start --role verifier` fell to the workers' auto mode.
            if role == RunRole::Verifier {
                p.permission_mode = Some(PermissionMode::DontAsk);
                allow.extend(owned(VERDICT_BASH));
                // The sandbox holds only Bash. In auto mode (`agent_setup`) the edit tools wrote
                // outside the worktree without a card (Mac mini, 12/22); a verifier changes nothing.
                deny.extend(owned(EDIT_TOOLS));
                deny.extend(owned(BY_NAME));
            }
            p.allow_rules = Some(allow);
            p.deny_rules = Some(deny);
            // Tests that start a local server run inside the sandbox (M4 acceptance, 12/17).
            p.local_binding = Some(true);
        }
        RunRole::Captain => {}
    }
    p
}

/// A trial variant (§21.2) never reaches the outside world: only the picked result goes through
/// the normal PR flow. Its sandbox gets no push directory, SSH agent or escape (`sandbox_for`);
/// these rules stop the attempt before the sandbox has to.
pub const TRIAL_DENY: &[&str] = &[
    "Bash(git push*)",
    "Bash(* git push*)",
    "Bash(gh pr *)",
    "Bash(gh api *)",
    "Bash(gh release *)",
    "Bash(gh repo *)",
    "Bash(capi trial *)",
    "Bash(quoll trial *)",
    "Bash(capi eval *)",
    "Bash(quoll eval *)",
];

/// The role's rules plus [`TRIAL_DENY`], and no way out of the sandbox.
#[must_use]
pub fn with_trial_rules(policy: RunPolicy) -> RunPolicy {
    let mut p = policy;
    let mut deny = p.deny_rules.take().unwrap_or_default();
    deny.extend(owned(TRIAL_DENY));
    p.deny_rules = Some(deny);
    p.sandbox_escape = Some(false);
    p
}

/// A worker without Captain's limits (Luke 12/23: "Remove the restrictions on workers , rely on
/// auto mode for checking"): `confine` is what is left of the sandbox, and of the refused commands only those about how
/// work lands. Bash loses its blanket allow: auto mode ignores it, and where Claude cannot run in
/// auto mode it would leave every command unchecked.
#[must_use]
pub fn without_worker_limits(policy: RunPolicy, confine: Confine) -> RunPolicy {
    let mut p = policy;
    if let Some(allow) = p.allow_rules.as_mut() {
        allow.retain(|r| r != "Bash");
    }
    if let Some(deny) = p.deny_rules.as_mut() {
        deny.retain(|r| {
            !DANGEROUS_BASH.contains(&r.as_str()) || LANDING_BASH.contains(&r.as_str())
        });
    }
    p.confine = Some(confine);
    p
}

/// A verifier in the workers' looser sandbox: it can fill build caches and fetch dependencies. It
/// keeps every refused command and stays without the edit tools. Outside the sandbox it runs only
/// the repository's own commands, such as tests that need a cloud sign-in: closed in, it failed work
/// whose tests it could not run (Luke 12/24). The daemon refuses it the rest (`allow_unasked`),
/// so it never asks the person.
#[must_use]
pub fn with_looser_verifier(policy: RunPolicy, confine: Confine) -> RunPolicy {
    let mut p = policy;
    if let Some(allow) = p.allow_rules.as_mut() {
        allow.retain(|r| r != "Bash");
    }
    p.confine = Some(confine);
    p.sandbox_escape = Some(true);
    p
}

/// A leader that may look anywhere and write nothing of the repository. A yes could not
/// change that, so it cannot ask to leave the sandbox either.
#[must_use]
pub fn with_open_reads(policy: RunPolicy, confine: Confine) -> RunPolicy {
    let mut p = policy;
    if let Some(allow) = p.allow_rules.as_mut() {
        allow.retain(|r| r != "Bash");
    }
    p.sandbox_escape = Some(false);
    p.confine = Some(confine);
    p
}

/// A session that answers about a finished task (`service/follow_up.rs`): the leader's lock for
/// either role. Applied after `agent_setup`, so `agents.permissionMode: auto` does not reopen
/// it: what no rule allows is refused, not judged. The person's MCP tools are lookups only.
#[must_use]
pub fn with_follow_up_rules(policy: RunPolicy) -> RunPolicy {
    let mut p = policy;
    if let Some(tools) = p.allowed_tools.as_mut() {
        tools.retain(|t| !EDIT_TOOLS.contains(&t.as_str()));
    }
    let mut deny = p.deny_rules.take().unwrap_or_default();
    deny.extend(git_writes());
    deny.extend(owned(TRIAL_DENY));
    p.deny_rules = Some(deny);
    p.permission_mode = Some(PermissionMode::DontAsk);
    p.sandbox_escape = Some(false);
    p.read_only_cwd = Some(true);
    if p.no_user_mcp == Some(false) {
        p.gate_user_mcp = Some(true);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leader_is_locked_whatever_the_caller_passes() {
        let p = with_role_rules(
            RunRole::Leader,
            Some(RunPolicy {
                allowed_tools: Some(vec!["Edit".into()]),
                deny_rules: Some(vec!["Bash(x)".into()]),
                ..RunPolicy::default()
            }),
        );
        assert_eq!(
            p.allowed_tools.as_deref(),
            Some(&owned(OPEN_BASH_ALLOW)[..])
        );
        let deny = p.deny_rules.unwrap();
        assert!(deny.contains(&"Bash(git commit*)".to_owned()));
        assert!(deny.contains(&"Bash(x)".to_owned()));
        assert_eq!(p.permission_mode, Some(PermissionMode::DontAsk));
        assert_eq!(p.read_only_cwd, Some(true));
    }

    #[test]
    fn trial_variant_cannot_push_or_open_a_pr() {
        let p = with_trial_rules(with_role_rules(RunRole::Worker, None));
        let deny = p.deny_rules.unwrap_or_default();
        for r in [
            "Bash(git push*)",
            "Bash(gh pr *)",
            "Bash(*--no-verify*)",
            "Bash(git worktree *)",
        ] {
            assert!(deny.contains(&r.to_owned()), "{r}");
        }
        assert_eq!(p.sandbox_escape, Some(false));
    }

    #[test]
    fn a_follow_up_cannot_write_whatever_mode_agents_run_in() {
        let mut p = with_role_rules(RunRole::Worker, None);
        p.permission_mode = Some(PermissionMode::Auto);
        p.no_user_mcp = Some(false);
        let p = with_follow_up_rules(p);
        let tools = p.allowed_tools.unwrap_or_default();
        assert!(tools.contains(&"Read".to_owned()) && tools.contains(&"Bash".to_owned()));
        assert!(
            !tools
                .iter()
                .any(|t| t == "Edit" || t == "Write" || t == "NotebookEdit")
        );
        let deny = p.deny_rules.unwrap_or_default();
        assert!(deny.contains(&"Bash(git commit*)".to_owned()));
        assert_eq!(p.permission_mode, Some(PermissionMode::DontAsk));
        assert_eq!(
            (p.sandbox_escape, p.read_only_cwd),
            (Some(false), Some(true))
        );
        assert_eq!(p.gate_user_mcp, Some(true));
    }

    #[test]
    fn worker_keeps_the_deny_list_and_may_escape() {
        let p = with_role_rules(RunRole::Worker, None);
        let deny = p.deny_rules.unwrap();
        for r in [
            "git worktree *",
            "git stash",
            "git stash *",
            "*--no-verify*",
        ] {
            assert!(deny.contains(&format!("Bash({r})")), "{r}");
        }
        // A cache outside the worktree is the person's call, on a card.
        let rm: Vec<_> = deny.iter().filter(|r| r.contains("rm -rf")).collect();
        assert!(
            !rm.is_empty() && rm.iter().all(|r| !r.contains('*')),
            "{rm:?}"
        );
        assert_eq!(p.sandbox_escape, Some(true));
        assert_eq!(p.allowed_tools.as_deref(), Some(&owned(WORKER_TOOLS)[..]));
        assert_eq!(
            p.permission_mode, None,
            "workers take agents.permissionMode"
        );
        let v = with_role_rules(RunRole::Verifier, None);
        assert_eq!(v.sandbox_escape, Some(false));
        assert_eq!(v.permission_mode, Some(PermissionMode::DontAsk));
        let deny = v.deny_rules.unwrap_or_default();
        assert!(EDIT_TOOLS.iter().all(|t| deny.iter().any(|d| d == t)));
        assert!(BY_NAME.iter().all(|t| deny.iter().any(|d| d == t)));
        assert_eq!(
            with_role_rules(RunRole::Captain, None),
            RunPolicy::default()
        );
    }

    #[test]
    fn a_looser_verifier_still_changes_nothing_and_never_asks() {
        let before = with_role_rules(RunRole::Verifier, None);
        let p = with_looser_verifier(before.clone(), Confine::Personal);
        assert_eq!(p.confine, Some(Confine::Personal));
        assert_eq!(p.sandbox_escape, Some(true));
        assert_eq!(p.deny_rules, before.deny_rules);
        let mut allow = owned(&["Read", "Grep", "Glob"]);
        allow.extend(owned(VERDICT_BASH));
        assert_eq!(
            p.allow_rules,
            Some(allow),
            "its verdict is not left to auto mode"
        );
    }

    #[test]
    fn a_leader_that_looks_anywhere_still_changes_nothing() {
        let before = with_role_rules(RunRole::Leader, None);
        let p = with_open_reads(before.clone(), Confine::ReadOnly);
        assert_eq!(p.deny_rules, before.deny_rules);
        assert_eq!(p.allow_rules, Some(owned(&["Read", "Grep", "Glob"])));
        assert_eq!(
            (p.sandbox_escape, p.read_only_cwd),
            (Some(false), Some(true))
        );
    }

    /// `quoll` is the same command since 12/24, and only these rules keep an agent from stopping
    /// the daemon.
    #[test]
    fn what_capi_may_not_do_quoll_may_not_either() {
        for list in [DANGEROUS_BASH, LANDING_BASH, TRIAL_DENY] {
            let named = |name: &str| -> Vec<String> {
                let start = format!("Bash({name} ");
                let rules = list.iter().filter_map(|r| r.strip_prefix(&start));
                rules.map(ToOwned::to_owned).collect()
            };
            assert!(!named("capi").is_empty());
            assert_eq!(named("capi"), named("quoll"));
        }
    }

    #[test]
    fn a_trial_without_a_sandbox_still_pushes_nothing() {
        let p = with_trial_rules(with_role_rules(RunRole::Worker, None));
        let deny = without_worker_limits(p, Confine::Nothing).deny_rules;
        let deny = deny.unwrap_or_default();
        assert!(TRIAL_DENY.iter().all(|r| deny.iter().any(|d| d == r)));
    }

    #[test]
    fn a_worker_without_limits_keeps_only_the_rules_about_landing() {
        assert!(LANDING_BASH.iter().all(|r| DANGEROUS_BASH.contains(r)));
        let mut p = with_role_rules(RunRole::Worker, None);
        p.deny_rules
            .get_or_insert_default()
            .push("Bash(mine *)".into());
        let p = without_worker_limits(p, Confine::Personal);
        assert_eq!(p.confine, Some(Confine::Personal));
        assert_eq!(p.allow_rules, Some(owned(&["Read", "Grep", "Glob"])));
        let mut want = owned(LANDING_BASH);
        want.extend(owned(STAY_ON_TASK_BRANCH));
        want.push("Bash(mine *)".into());
        let (mut got, mut want) = (p.deny_rules.unwrap_or_default(), want);
        got.sort();
        want.sort();
        assert_eq!(got, want);
    }
}
