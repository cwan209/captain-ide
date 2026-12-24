//! How a Claude Code run starts: arguments, environment, per-run files, preconditions.

use std::collections::BTreeMap;

use captain_protocol::network_env::network_env;
use serde_json::{Value, json};

use super::sandbox::personal_files;
use super::settings::{McpHook, Writes, build_settings};
use crate::role_prompt::{role_prompt, task_language, with_less_sandbox};
use crate::types::{
    AgentRole, AutoApprove, Confine, LaunchKind, LaunchPlan, PermissionMode, PlanError,
    Precondition, SetupFile, SpawnSpec,
};

/// Variables copied from the daemon's environment. Everything else is dropped: a daemon started
/// from inside another Claude session carries `CLAUDE_CODE_*` variables that change the child's
/// behaviour, and some (`DISABLE_TELEMETRY`, `DO_NOT_TRACK`…) switch off the inbox socket.
pub const ENV_ALLOWLIST: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    // Where Docker listens with Colima, Rancher or Podman: without them tests find no Docker.
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "TESTCONTAINERS_HOST_OVERRIDE",
    "TESTCONTAINERS_DOCKER_SOCKET_OVERRIDE",
    "TESTCONTAINERS_RYUK_DISABLED",
];

/// Copied for Claude itself only, not for the verify shell: where Claude keeps its config
/// (`.claude.json`, so workspace trust, and `~/.claude`), and a sign-in that does not live there. A
/// test install sets both so its agents never read or write the person's own Claude config.
pub const CLAUDE_ENV: [&str; 2] = ["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN"];

/// Where Claude keeps a session's scratch files, and the `$TMPDIR` of its sandboxed commands.
const TMP_ENV: &str = "CLAUDE_CODE_TMPDIR";

/// Claude Code runs the scheduled tasks kept in a folder (`.claude/scheduled_tasks.json`) in any
/// session open there, and hands it their prompts like typed ones: a checkpoint of the person's old
/// setup ran in Captain's session (real use, 12/24). Captain has a scheduler of its own.
const NO_CRON_ENV: &str = "CLAUDE_CODE_DISABLE_CRON";

/// Unix socket paths are limited to 104 bytes on macOS (108 on Linux).
pub const MAX_SOCKET_PATH: usize = 103;

fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) if i > 0 => path.get(..i).unwrap_or("/"),
        _ => "/",
    }
}

/// What a Claude process gets of the daemon's own environment.
pub(super) fn host_env(host: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for &key in ENV_ALLOWLIST.iter().chain(&CLAUDE_ENV) {
        if let Some(v) = host.get(key).filter(|v| !v.is_empty()) {
            env.insert(key.to_owned(), v.clone());
        }
    }
    env.extend(network_env(host));
    env.insert(NO_CRON_ENV.into(), "1".into());
    env
}

#[must_use]
pub fn build_env(spec: &SpawnSpec, kind: LaunchKind) -> BTreeMap<String, String> {
    let mut env = host_env(&spec.host_env);
    // Agents call `capi`; the daemon's own copy comes first so agent and daemon never differ.
    let cap_dir = dirname(&spec.cap_path);
    let path = env
        .get("PATH")
        .map_or_else(|| cap_dir.to_owned(), |p| format!("{cap_dir}:{p}"));
    env.insert("PATH".into(), path);
    // Belt and braces with disableClaudeAiConnectors.
    if !claude_ai_connectors(spec) {
        env.insert("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into());
    }
    if let Some(sock) = spec
        .sandbox
        .as_ref()
        .and_then(|s| s.ssh_agent_socket.clone())
    {
        env.insert("SSH_AUTH_SOCK".into(), sock);
    }
    if kind == LaunchKind::Pty {
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
    }
    if let Some(dir) = &spec.tmp_dir {
        env.insert(TMP_ENV.into(), dir.clone());
    }
    for (k, v) in &spec.captain_env {
        env.insert(k.clone(), v.clone());
    }
    env
}

/// The person's claude.ai connectors: Captain's by default, another role's only when asked.
fn claude_ai_connectors(spec: &SpawnSpec) -> bool {
    spec.policy
        .claude_ai_connectors
        .unwrap_or(spec.role == AgentRole::Captain)
}

/// JSON with two-space indent and a final newline, as `JSON.stringify(v, null, 2)` writes it.
fn pretty(v: &Value) -> Result<String, PlanError> {
    serde_json::to_string_pretty(v)
        .map(|s| format!("{s}\n"))
        .map_err(|e| PlanError(format!("settings: {e}")))
}

/// `String(n)` for a budget: integers without a fraction.
fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

#[allow(clippy::too_many_lines)] // one flag list in the order Claude gets it; split, it reads worse
pub fn plan(spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
    // `Some(false)`: headless whatever the role (a trial variant's worker, §21.2), so its cost is
    // exact and `--max-budget-usd` caps it.
    let kind = if spec.interactive == Some(false)
        || (spec.interactive != Some(true)
            && matches!(spec.role, AgentRole::Captain | AgentRole::Verifier))
    {
        LaunchKind::Headless
    } else {
        LaunchKind::Pty
    };
    let settings_path = format!("{}/claude-settings.json", spec.run_dir);
    let mcp_path = format!("{}/mcp.json", spec.run_dir);
    let p = &spec.policy;
    let mcp_servers = p.mcp_servers.clone().unwrap_or_default();
    let inbox_path = format!("{}/inbox.sock", spec.run_dir);
    if inbox_path.len() > MAX_SOCKET_PATH {
        return Err(PlanError(format!(
            "inbox socket path is {} bytes, over the {MAX_SOCKET_PATH}-byte limit: {inbox_path}",
            inbox_path.len()
        )));
    }

    let mut args: Vec<String> = Vec::new();
    let mut push = |a: &[&str]| args.extend(a.iter().map(|s| (*s).to_owned()));
    if kind == LaunchKind::Headless {
        // stream-json output requires --verbose in print mode.
        push(&[
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ]);
    }
    // A resume keeps the session id; a fresh run pre-allocates it so hooks match at once.
    if spec.resume.is_none() {
        push(&["--session-id", &spec.session_ref]);
    } else {
        push(&["--resume", &spec.session_ref]);
    }
    push(&["--model", &spec.model]);
    if let Some(effort) = &spec.effort {
        push(&["--effort", effort]);
    }
    push(&["--settings", &settings_path]);
    push(&["--messaging-socket-path", &inbox_path]);
    // On resume Claude reuses the system prompt recorded at the first request.
    if spec.resume.is_none() {
        let prompt = role_prompt(
            spec.role,
            spec.place,
            task_language(&spec.brief),
            p.reply_language,
        );
        let prompt = match p.confine {
            Some(c) => with_less_sandbox(&prompt, c),
            None => prompt,
        };
        let full = match &p.append_prompt {
            Some(extra) => format!("{prompt}\n\n{extra}"),
            None => prompt,
        };
        push(&["--append-system-prompt", &full]);
    }
    // --tools limits which tools exist; --allowedTools only pre-approves. One comma-separated
    // value, the form Claude documents for --tools.
    if let Some(tools) = &p.allowed_tools {
        push(&["--tools", &tools.join(",")]);
    }
    // MCP tools run without asking only where the daemon says so; everything else asks.
    let mut allow: Vec<String> = p.allow_rules.clone().unwrap_or_default();
    for name in mcp_servers.keys() {
        match p.mcp_auto_approve.as_ref().and_then(|a| a.get(name)) {
            None | Some(AutoApprove::All(false)) => {}
            Some(AutoApprove::All(true)) => allow.push(format!("mcp__{name}")),
            Some(AutoApprove::Tools(tools)) => {
                allow.extend(tools.iter().map(|t| format!("mcp__{name}__{t}")));
            }
        }
    }
    if !allow.is_empty() {
        push(&["--allowedTools"]);
        args.extend(allow);
    }
    let mut push = |a: &[&str]| args.extend(a.iter().map(|s| (*s).to_owned()));
    let deny: Vec<String> = p
        .disallowed_tools
        .iter()
        .flatten()
        .chain(p.deny_rules.iter().flatten())
        .cloned()
        .collect();
    if !deny.is_empty() {
        push(&["--disallowedTools"]);
        args.extend(deny);
    }
    let mut push = |a: &[&str]| args.extend(a.iter().map(|s| (*s).to_owned()));
    // Always explicit: Claude's own default moved to auto mode in 2.1.348. The daemon picks auto
    // for workers on purpose (Luke 12/20); a caller that names no mode gets the old asking mode.
    push(&[
        "--permission-mode",
        p.permission_mode
            .unwrap_or(PermissionMode::AcceptEdits)
            .as_str(),
    ]);
    if !mcp_servers.is_empty() {
        push(&[&format!("--mcp-config={mcp_path}")]);
    }
    // Strict: only the servers in --mcp-config, never the person's own (plugins brought theirs in
    // otherwise, Mac mini 12/17).
    if p.no_user_mcp != Some(false) {
        push(&["--strict-mcp-config"]);
    }
    if p.load_user_settings != Some(true) {
        push(&["--setting-sources", "project,local"]);
    }
    if kind == LaunchKind::Headless {
        if let Some(b) = p.max_budget_usd {
            push(&["--max-budget-usd", &js_number(b)]);
        }
        if let Some(t) = p.max_turns {
            push(&["--max-turns", &t.to_string()]);
        }
    }

    let first = match &spec.resume {
        None => spec.brief.clone(),
        Some(r) => r.note.clone().unwrap_or_else(|| spec.brief.clone()),
    };
    let mut stdin_lines = None;
    if first.is_empty() {
        // No first message: a TUI waits at its prompt, a stream-json session waits on stdin.
    } else if kind == LaunchKind::Pty {
        // Variadic flags swallow a trailing prompt unless `--` ends the options (spike §4).
        args.push("--".into());
        args.push(super::input::as_message(&first));
    } else {
        stdin_lines = Some(vec![user_line(&first)]);
    }

    // `-p` skips the trust dialog, so only interactive runs need the directory trusted.
    let preconditions = if kind == LaunchKind::Pty {
        vec![Precondition::WorkspaceTrust {
            path: spec.cwd.clone(),
        }]
    } else {
        Vec::new()
    };

    // The MCP file holds tokens: closed to the agent like Captain's own secrets.
    let sandbox = spec.sandbox.clone().map(|mut s| {
        if !mcp_servers.is_empty() {
            s.secret_files
                .get_or_insert_with(Vec::new)
                .push(mcp_path.clone());
        }
        if p.sandbox_escape == Some(false) {
            s.allow_escape = Some(false);
        }
        if p.sandbox_auto_allow == Some(false) {
            s.auto_allow = Some(false);
        }
        if p.read_only_cwd == Some(true) {
            s.read_only_dirs = Some(vec![spec.cwd.clone()]);
        }
        if p.local_binding == Some(true) {
            s.allow_local_binding = Some(true);
        }
        s.confine = p.confine;
        // The sandbox compares resolved paths: macOS's `/tmp` is `/private/tmp`.
        s.tmp_dir = spec.tmp_dir.as_ref().map(|d| {
            std::fs::canonicalize(d).map_or_else(|_| d.clone(), |r| r.display().to_string())
        });
        s
    });

    let ask = match &sandbox {
        Some(s) if s.confine == Some(Confine::Personal) => personal_files(s),
        _ => Vec::new(),
    };
    let own: Vec<String> = mcp_servers.keys().cloned().collect();
    let settings = build_settings(
        &spec.cap_path,
        sandbox.as_ref(),
        claude_ai_connectors(spec),
        McpHook {
            gate: (p.gate_user_mcp == Some(true)).then_some(own.as_slice()),
            reads: p.allow_reads == Some(true),
        },
        match (&p.writes_only_in, &sandbox) {
            (Some(dir), _) => Writes::OnlyIn(dir),
            (None, Some(s)) => Writes::KeepOut {
                captain_home: &s.captain_home,
                own: &spec.cwd,
                ask: &ask,
            },
            (None, None) => Writes::Unchecked,
        },
    );
    let mut setup_files = vec![SetupFile {
        path: settings_path,
        content: pretty(&settings)?,
        mode: Some(0o600),
    }];
    if !mcp_servers.is_empty() {
        setup_files.push(SetupFile {
            path: mcp_path,
            content: pretty(&json!({ "mcpServers": mcp_servers }))?,
            mode: Some(0o600),
        });
    }

    Ok(LaunchPlan {
        kind,
        file: spec.agent_path.clone().unwrap_or_else(|| "claude".into()),
        args,
        env: build_env(spec, kind),
        cwd: spec.cwd.clone(),
        session_ref: spec.session_ref.clone(),
        inbox_path: Some(inbox_path),
        idle_at_start: first.is_empty(),
        stdin_lines,
        setup_files,
        preconditions,
    })
}

/// One user message on a stream-json stdin, where Claude runs `/clear` as well.
#[must_use]
pub fn user_line(text: &str) -> Value {
    json!({ "type": "user", "message": { "role": "user", "content": super::input::as_message(text) } })
}
