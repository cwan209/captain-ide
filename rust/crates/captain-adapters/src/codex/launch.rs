//! How a Codex run starts (codex-cli 0.180.0): its terminal, with everything of Quoll's given as
//! `-c` values, so the person's own `~/.codex` is read but never written.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::instructions::instructions;
use super::toml::{array, string, table};
use super::{hooks, permissions, servers};
use crate::claude_code::input::as_message;
use crate::claude_code::launch::build_env;
use crate::types::{
    AgentRole, LaunchKind, LaunchPlan, PermissionMode, PlanError, RunPolicy, SetupFile, SpawnSpec,
};

/// Copied for Codex itself: where it keeps its settings, and a sign-in that does not live there.
const CODEX_ENV: [&str; 3] = ["CODEX_HOME", "CODEX_API_KEY", "OPENAI_API_KEY"];

/// Means nothing to Codex.
const CLAUDES: &str = "CLAUDE";

/// The model name that leaves the choice to Codex.
const OWN_CHOICE: &str = "codex";

/// Whether `model` is one that Codex runs, not Claude Code.
#[must_use]
pub fn is_codex_model(model: &str) -> bool {
    let name = model.to_ascii_lowercase();
    name == OWN_CHOICE || name.starts_with("gpt-")
}

fn env(spec: &SpawnSpec) -> BTreeMap<String, String> {
    let mut env = build_env(spec, LaunchKind::Pty);
    env.retain(|k, _| !k.starts_with(CLAUDES) && k != "ENABLE_CLAUDEAI_MCP_SERVERS");
    for key in CODEX_ENV {
        if let Some(v) = spec.host_env.get(key).filter(|v| !v.is_empty()) {
            env.insert(key.to_owned(), v.clone());
        }
    }
    // Bash takes a command on a socket for a remote login, and reads ~/.bashrc, when this is unset.
    env.insert("SHLVL".to_owned(), "1".to_owned());
    env
}

/// What decides about a step outside the sandbox.
fn approvals(p: &RunPolicy) -> [String; 2] {
    let (policy, reviewer) = match p.permission_mode {
        // What may not leave the sandbox has nothing to ask.
        _ if p.sandbox_escape == Some(false) => ("never", "user"),
        Some(PermissionMode::Auto) => ("on-request", "auto_review"),
        Some(PermissionMode::DontAsk | PermissionMode::Plan) => ("never", "user"),
        Some(PermissionMode::Default | PermissionMode::AcceptEdits) | None => {
            ("on-request", "user")
        }
    };
    [
        format!("approval_policy={}", string(policy)),
        format!("approvals_reviewer={}", string(reviewer)),
    ]
}

/// Codex asks about every new directory; this one Quoll made, or the person chose it. It looks for
/// the real path: under a symbolic link it stopped at its question (Mac mini, 12/25).
fn trusted(cwd: &str) -> String {
    let real = std::fs::canonicalize(cwd).ok();
    let dirs = real.map(|p| p.display().to_string()).into_iter();
    let dirs: BTreeSet<String> = dirs.chain([cwd.to_owned()]).collect();
    let trust = table([("trust_level", string("trusted"))]);
    table(dirs.iter().map(|d| (d, trust.clone())))
}

pub fn plan(spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
    if spec.role == AgentRole::Captain || spec.interactive == Some(false) {
        return Err(PlanError(format!(
            "Codex leads, works and checks only in its terminal so far, and is not the chat's agent; \"{}\" cannot be the model here",
            spec.model
        )));
    }
    let p = &spec.policy;
    let deny: Vec<&String> = p.deny_rules.iter().flatten().collect();
    let deny_file = (!deny.is_empty()).then(|| format!("{}/codex-deny.json", spec.run_dir));
    let asks = p.sandbox_escape != Some(false)
        && !matches!(
            p.permission_mode,
            Some(PermissionMode::Auto | PermissionMode::DontAsk | PermissionMode::Plan)
        );

    let mut config = vec![
        format!("developer_instructions={}", string(&instructions(spec))),
        format!("projects={}", trusted(&spec.cwd)),
        // A repository's rules are often in Claude's file alone.
        format!(
            "project_doc_fallback_filenames={}",
            array([string("CLAUDE.md")])
        ),
        // Commands run with the PATH they are given. A login shell and Codex's copy of the person's
        // shell put their own `capi` first, which talks to another Quoll (Mac mini, 12/25).
        "allow_login_shell=false".to_owned(),
        "features.shell_snapshot=false".to_owned(),
        "check_for_update_on_startup=false".to_owned(),
        // The person's own program for the end of a turn: Quoll tells them what they need to know.
        "notify=[]".to_owned(),
        "tui.show_tooltips=false".to_owned(),
    ];
    // Plugins and apps bring MCP servers too, which act with the person's accounts.
    if p.load_user_settings != Some(true) || p.no_user_mcp != Some(false) {
        config.push("features.plugins=false".to_owned());
        config.push("features.apps=false".to_owned());
    }
    if let Some(effort) = &spec.effort {
        config.push(format!("model_reasoning_effort={}", string(effort)));
    }
    config.extend(approvals(p));
    config.extend(permissions::config(spec));
    config.extend(servers::config(spec));
    config.extend(hooks::config(&spec.cap_path, asks, deny_file.as_deref()));

    let mut args: Vec<String> = Vec::new();
    if spec.resume.is_some() {
        args.extend(["resume".to_owned(), spec.session_ref.clone()]);
    }
    // Its own process: the shared one serves the person's other Codex sessions, and outlives this.
    args.push("--no-daemon".to_owned());
    if !spec.model.eq_ignore_ascii_case(OWN_CHOICE) {
        args.extend(["--model".to_owned(), spec.model.clone()]);
    }
    for value in config {
        args.extend(["-c".to_owned(), value]);
    }
    let first = match &spec.resume {
        None => spec.brief.clone(),
        Some(r) => r.note.clone().unwrap_or_else(|| spec.brief.clone()),
    };
    if !first.is_empty() {
        args.extend(["--".to_owned(), as_message(&first)]);
    }

    let setup_files = deny_file
        .map(|path| SetupFile {
            path,
            content: format!("{}\n", json!(deny)),
            mode: Some(0o600),
        })
        .into_iter()
        .collect();
    Ok(LaunchPlan {
        kind: LaunchKind::Pty,
        file: spec.agent_path.clone().unwrap_or_else(|| "codex".into()),
        args,
        env: env(spec),
        cwd: spec.cwd.clone(),
        session_ref: spec.session_ref.clone(),
        inbox_path: None,
        idle_at_start: first.is_empty(),
        stdin_lines: None,
        setup_files,
        preconditions: Vec::new(),
    })
}
