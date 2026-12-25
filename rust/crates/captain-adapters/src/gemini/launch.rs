//! How a Gemini run starts (agy 1.6.4): its terminal, with everything of Quoll's in the run's own
//! folder or on the command line, so the person's `~/.gemini` is read but never written by Quoll.

use std::collections::BTreeMap;

use serde_json::json;

use super::instructions::instructions;
use super::{hooks, permissions};
use crate::claude_code::input::as_message;
use crate::claude_code::launch::build_env;
use crate::types::{AgentRole, LaunchKind, LaunchPlan, PlanError, SetupFile, SpawnSpec};

/// Copied for agy itself: a key that takes the place of a sign-in, and where to use it.
const GEMINI_ENV: [&str; 2] = ["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"];

/// Means nothing to agy.
const CLAUDES: &str = "CLAUDE";

/// The model name that leaves the choice to agy.
const OWN_CHOICE: &str = "gemini";

/// Whether `model` is one that agy runs.
#[must_use]
pub fn is_gemini_model(model: &str) -> bool {
    let name = model.to_ascii_lowercase();
    name == OWN_CHOICE || name.starts_with("gemini-")
}

fn env(spec: &SpawnSpec) -> BTreeMap<String, String> {
    let mut env = build_env(spec, LaunchKind::Pty);
    env.retain(|k, _| !k.starts_with(CLAUDES) && k != "ENABLE_CLAUDEAI_MCP_SERVERS");
    for key in GEMINI_ENV {
        if let Some(v) = spec.host_env.get(key).filter(|v| !v.is_empty()) {
            env.insert(key.to_owned(), v.clone());
        }
    }
    // An update in the middle of a run is the person's to start.
    env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "true".to_owned());
    env
}

/// agy has no `max`.
fn effort(level: &str) -> &str {
    if level == "max" { "xhigh" } else { level }
}

fn pretty(v: &serde_json::Value) -> String {
    format!("{v:#}\n")
}

pub fn plan(spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
    if spec.role != AgentRole::Worker || spec.interactive == Some(false) {
        return Err(PlanError(format!(
            "Gemini only works on tasks so far, in its terminal; \"{}\" cannot be the model here",
            spec.model
        )));
    }
    let own_dir = format!("{}/agy", spec.run_dir);
    let rules_file = format!("{}/gemini-rules.json", spec.run_dir);
    let rules = permissions::rules(spec, &own_dir);
    let mut trusted = permissions::both(&spec.cwd);
    trusted.extend(permissions::both(&own_dir));
    let settings = json!({
        "enableTerminalSandbox": spec.sandbox.is_some(),
        "permissions": permissions::config(spec, &rules),
        // By default a message typed while it works waits for the end of the turn.
        "queuedMessages": "send-immediately",
        "showFeedbackSurvey": false,
        "showTips": false,
        // agy asks about every new directory; this one Quoll made, or the person chose it.
        "trustedWorkspaces": trusted,
    });

    let mut args: Vec<String> = Vec::new();
    let mut flag = |name: &str, value: &str| args.extend([name.to_owned(), value.to_owned()]);
    flag("--add-dir", &own_dir);
    flag("--settings", &settings.to_string());
    // With a Google account agy starts in `auto`, where a model looks at every command that leaves the
    // sandbox: 12 to 19 s and part of the quota for each `capi`, though `capi hook` has decided.
    flag("--mode", "accept-edits");
    flag("--log-file", &format!("{}/agy.log", spec.run_dir));
    if !spec.model.eq_ignore_ascii_case(OWN_CHOICE) {
        flag("--model", &spec.model);
    }
    if let Some(level) = &spec.effort {
        flag("--effort", effort(level));
    }
    let first = match &spec.resume {
        None => &spec.brief,
        Some(r) => {
            flag("--conversation", &spec.session_ref);
            r.note.as_ref().unwrap_or(&spec.brief)
        }
    };
    if !first.is_empty() {
        flag("-i", &as_message(first));
    }
    // Its own process: the shared one serves the person's other sessions, and outlives this.
    args.insert(0, "--no-server".to_owned());

    let file = |path: String, content: String| SetupFile {
        path,
        content,
        mode: Some(0o600),
    };
    Ok(LaunchPlan {
        kind: LaunchKind::Pty,
        file: spec.agent_path.clone().unwrap_or_else(|| "agy".into()),
        idle_at_start: first.is_empty(),
        args,
        env: env(spec),
        cwd: spec.cwd.clone(),
        session_ref: spec.session_ref.clone(),
        inbox_path: None,
        stdin_lines: None,
        setup_files: vec![
            file(
                format!("{own_dir}/.agents/hooks.json"),
                pretty(&hooks::config(&spec.cap_path, &rules_file)),
            ),
            file(format!("{own_dir}/AGENTS.md"), instructions(spec)),
            file(rules_file, pretty(&json!(rules))),
        ],
        preconditions: Vec::new(),
    })
}
