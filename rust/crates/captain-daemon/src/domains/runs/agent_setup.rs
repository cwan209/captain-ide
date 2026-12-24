//! What agents get from `~/.captain/config.json` (§15, TS `agentConfig.ts` `agentSetupFor` and
//! the `agentSetup` closure of `lifecycle/startup.ts`): MCP servers per role, with
//! `{{secret:name}}` filled from `~/.captain/secrets`, whether the person's own Claude settings
//! load, and the connectors' proxy servers (plugged in by the connectors domain).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use captain_adapters::{AutoApprove, Confine, PermissionMode, RunPolicy};
use captain_core::RunRole;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

/// MCP servers that reach an agent through the daemon (the connectors' proxy, §21).
pub trait McpServerSource: Send + Sync {
    /// Servers for a run of `role`, authenticated by its run token.
    fn servers_for(&self, role: RunRole, run_token: &str) -> Map<String, Value>;
    /// Tools of those servers that run without asking, per server.
    fn auto_approve_for(&self, names: &[String]) -> BTreeMap<String, Vec<String>>;
}

#[derive(Debug, Clone, Default, Deserialize)]
struct McpSection {
    servers: BTreeMap<String, Map<String, Value>>,
    #[serde(default)]
    roles: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentsSection {
    load_user_settings: Option<bool>,
    user_mcp: Option<bool>,
    permission_mode: Option<AgentMode>,
    worker_limits: Option<WorkerLimits>,
}

/// `agents.workerLimits`: what holds the commands of a worker, a verifier and the person's checks,
/// those of a trial too. For a leader and Captain see [`AgentConfig::reader_confine`]; a session
/// about a finished task keeps its sandbox whatever it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerLimits {
    /// Claude's auto mode alone, for a verifier too (Luke 12/24: the looser sandbox stopped mostly
    /// what a task needed). It lets a worker change `~/.zshrc` without asking (Mac mini 12/23),
    /// which Luke accepts. Only with `permissionMode: auto`.
    #[default]
    Auto,
    /// Claude's auto mode, and a sandbox that closes only the person's own settings, their keys and
    /// Captain's files. Like `auto`, only with `permissionMode: auto`.
    Personal,
    /// Also Captain's sandbox and its list of refused commands, as before 12/23.
    Sandbox,
}

/// `agents.permissionMode`: how a run handles a call no rule covers. `auto`: every role, the ones
/// that never ask included. `acceptEdits`: workers ask; Captain, leaders and verifiers keep `dontAsk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentMode {
    /// Claude's classifier decides and a block goes back to the agent, so far fewer calls wait
    /// in Needs you (Luke 12/20: "所有任务都弄成 Auto Mode").
    #[default]
    Auto,
    /// A worker's such call asks the person in Needs you; roles that never ask refuse it (the
    /// behaviour before 12/20).
    AcceptEdits,
}

impl AgentMode {
    const fn permission_mode(self) -> PermissionMode {
        match self {
            Self::Auto => PermissionMode::Auto,
            Self::AcceptEdits => PermissionMode::AcceptEdits,
        }
    }
}

/// The parts of `config.json` that shape a run.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    mcp: Option<McpSection>,
    load_user_settings: bool,
    user_mcp: bool,
    mode: AgentMode,
    worker_limits: WorkerLimits,
    pub errors: Vec<String>,
}

impl Default for AgentConfig {
    /// Every agent works like the person's own Claude Code: their skills, plugins, settings, MCP
    /// servers and claude.ai connectors (Luke 12/21: "全部打开吧，什么都没有不好用").
    fn default() -> Self {
        Self {
            mcp: None,
            load_user_settings: true,
            user_mcp: true,
            mode: AgentMode::default(),
            worker_limits: WorkerLimits::default(),
            errors: Vec::new(),
        }
    }
}

const ROLES: [&str; 4] = ["captain", "leader", "worker", "verifier"];

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl AgentConfig {
    /// `config.json` in `home`; a missing file or a bad section is left out (and reported). When
    /// `agents` cannot be read the mode is the stricter one: the person may have asked for it, and
    /// a stray comma must not give agents more than that.
    #[must_use]
    pub fn load(home: &Path) -> Self {
        let mut out = Self::default();
        let raw = match std::fs::read_to_string(home.join("config.json")) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
            Err(e) => return out.unreadable("", format!("config.json cannot be read: {e}")),
        };
        let obj = match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(obj)) => obj,
            Ok(_) => return out.unreadable(&raw, "config.json: not a JSON object".into()),
            Err(e) => return out.unreadable(&raw, format!("config.json is not JSON: {e}")),
        };
        if let Some(v) = obj.get("agents") {
            match serde_json::from_value::<AgentsSection>(v.clone()) {
                Ok(a) => {
                    out.load_user_settings = a.load_user_settings != Some(false);
                    out.user_mcp = a.user_mcp != Some(false);
                    out.mode = a.permission_mode.unwrap_or_default();
                    out.worker_limits = a.worker_limits.unwrap_or_default();
                }
                Err(e) => {
                    out = out.unreadable(&raw, format!("config.json: ignoring \"agents\": {e}"));
                }
            }
        }
        if let Some(v) = obj.get("mcp") {
            match serde_json::from_value::<McpSection>(v.clone()) {
                Ok(m) => out.mcp = out.checked(m),
                Err(e) => out
                    .errors
                    .push(format!("config.json: ignoring \"mcp\": {e}")),
            }
        }
        out
    }

    /// Skills and MCP servers are on unless the person says no, so a file that names one of the two
    /// most likely turned it off: until it is mended, agents go without (exploratory 12/23). Not
    /// so for everyone else, whose agents need both.
    fn unreadable(mut self, raw: &str, error: String) -> Self {
        self.load_user_settings &= !raw.contains("\"loadUserSettings\"");
        self.user_mcp &= !raw.contains("\"userMcp\"");
        self.mode = AgentMode::AcceptEdits;
        self.worker_limits = WorkerLimits::Sandbox;
        self.errors.push(error);
        self
    }

    /// What is left of the sandbox for a worker with `policy`; `None`: all of it. Without auto mode
    /// nothing would judge its commands, so it keeps all of it.
    #[must_use]
    pub fn worker_confine(&self, policy: &RunPolicy) -> Option<Confine> {
        if policy.permission_mode != Some(PermissionMode::Auto) {
            return None;
        }
        match self.worker_limits {
            WorkerLimits::Personal => Some(Confine::Personal),
            WorkerLimits::Auto => Some(Confine::Nothing),
            WorkerLimits::Sandbox => None,
        }
    }

    /// What a leader and Captain keep where the worker has no sandbox: it was in the way of looking
    /// things up, but only it holds a `>` in a command back from the repository (Luke 12/24).
    #[must_use]
    pub fn reader_confine(&self, policy: &RunPolicy) -> Option<Confine> {
        (self.worker_confine(policy) == Some(Confine::Nothing)).then_some(Confine::ReadOnly)
    }

    /// The person's check commands run as freely as the worker's own.
    #[must_use]
    pub fn frees_checks(&self) -> bool {
        self.mode == AgentMode::Auto && self.worker_limits == WorkerLimits::Auto
    }

    fn checked(&mut self, m: McpSection) -> Option<McpSection> {
        if let Some(bad) = m.servers.keys().find(|n| !valid_name(n)) {
            self.errors.push(format!(
                "config.json: ignoring \"mcp\": server name {bad}: letters, digits, _ and - only"
            ));
            return None;
        }
        for (role, names) in &m.roles {
            if !ROLES.contains(&role.as_str()) {
                self.errors.push(format!(
                    "config.json: ignoring \"mcp\": unknown role mcp.roles.{role}"
                ));
                return None;
            }
            let unknown: Vec<&str> = names
                .iter()
                .filter(|n| !m.servers.contains_key(*n))
                .map(String::as_str)
                .collect();
            if !unknown.is_empty() {
                self.errors.push(format!(
                    "config.json: ignoring \"mcp\": mcp.roles.{role} names servers not in mcp.servers: {}",
                    unknown.join(", ")
                ));
                return None;
            }
        }
        Some(m)
    }
}

/// Replace every `{{secret:name}}` in the strings of `v`; `None` when a secret is missing.
fn fill(v: &Value, secret: &dyn Fn(&str) -> Option<String>, re: &Regex) -> Option<Value> {
    Some(match v {
        Value::String(s) => {
            let mut missing = false;
            let out = re.replace_all(s, |c: &regex::Captures<'_>| {
                secret(&c[1]).unwrap_or_else(|| {
                    missing = true;
                    String::new()
                })
            });
            if missing {
                return None;
            }
            Value::String(out.into_owned())
        }
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| fill(x, secret, re))
                .collect::<Option<Vec<_>>>()?,
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| Some((k.clone(), fill(x, secret, re)?)))
                .collect::<Option<Map<_, _>>>()?,
        ),
        other => other.clone(),
    })
}

/// Add `tool` to a fixed tool list (`--tools`); a run with none has every tool already.
fn add_tool(policy: &mut RunPolicy, tool: &str) {
    if let Some(t) = policy.allowed_tools.as_mut()
        && !t.iter().any(|x| x == tool)
    {
        t.push(tool.to_owned());
    }
}

/// Add this run's MCP servers and settings to its policy. A server whose secret is missing is
/// left out (and logged), so the run still starts; the agent then has no such tool.
#[must_use]
pub fn apply(
    mut policy: RunPolicy,
    cfg: &AgentConfig,
    home: &Path,
    role: RunRole,
    run_token: &str,
    proxy: Option<&Arc<dyn McpServerSource>>,
    trial: bool,
) -> RunPolicy {
    let mut servers: Map<String, Value> = Map::new();
    let mut auto: BTreeMap<String, AutoApprove> = BTreeMap::new();
    // A trial variant reaches nothing outside its worktree (§21.2): several of them do the same
    // task, so anything one did out there would be done once per variant.
    if let Some(p) = proxy.filter(|_| !trial) {
        let via = p.servers_for(role, run_token);
        let names: Vec<String> = via.keys().cloned().collect();
        for (n, tools) in p.auto_approve_for(&names) {
            auto.insert(n, AutoApprove::Tools(tools));
        }
        servers.extend(via);
    }
    if let Some(m) = &cfg.mcp
        && !trial
        && let Ok(re) = Regex::new(r"\{\{secret:([A-Za-z0-9_-]+)\}\}")
    {
        let secrets = home.join("secrets");
        let read = |name: &str| {
            std::fs::read_to_string(secrets.join(name))
                .ok()
                .map(|s| s.trim().to_owned())
        };
        for name in m.roles.get(role.as_str()).into_iter().flatten() {
            let Some(def) = m.servers.get(name) else {
                continue;
            };
            // config.json wins on a name clash: it is the person's explicit, file-level choice,
            // and a server written there by hand is trusted whole.
            if let Some(v) = fill(&Value::Object(def.clone()), &read, &re) {
                servers.insert(name.clone(), v);
                auto.insert(name.clone(), AutoApprove::All(true));
            } else {
                tracing::warn!(
                    role = role.as_str(),
                    server = name,
                    "MCP server left out of a run: a secret it names is missing from ~/.captain/secrets"
                );
            }
        }
    }
    if !servers.is_empty() {
        let mut all = policy.mcp_servers.take().unwrap_or_default();
        all.extend(servers);
        policy.mcp_servers = Some(all);
        let mut a = policy.mcp_auto_approve.take().unwrap_or_default();
        a.extend(auto);
        policy.mcp_auto_approve = Some(a);
    }
    policy.load_user_settings = Some(cfg.load_user_settings);
    let user_mcp = cfg.user_mcp && !trial;
    policy.no_user_mcp = Some(!user_mcp);
    policy.claude_ai_connectors = Some(user_mcp);
    if cfg.load_user_settings {
        // Skills come with the person's settings; a role with a fixed tool list needs the tool
        // that loads them. It asks for no permission, dontAsk included (Mac mini 12/21).
        add_tool(&mut policy, "Skill");
    }
    if user_mcp {
        // A fixed tool list without ToolSearch loads every MCP schema up front: 183 tools were
        // ~175k tokens a turn instead of ~47k (Mac mini 12/21).
        add_tool(&mut policy, "ToolSearch");
    }
    // A role that sets dontAsk (Captain, leaders, verifiers, plan checks) runs unattended. With
    // agents.permissionMode auto it runs in auto too (Luke 12/21: "所有的 agents 默认改为 auto
    // mode"): its --tools list, deny rules, read-only sandbox and drafts-only writes still hold,
    // and what no rule covers goes to the classifier instead of being refused. acceptEdits keeps
    // the old split: workers ask, these roles never do.
    let unattended = policy.permission_mode == Some(PermissionMode::DontAsk);
    policy.permission_mode = Some(match policy.permission_mode {
        Some(PermissionMode::DontAsk) if cfg.mode == AgentMode::Auto => PermissionMode::Auto,
        Some(m) => m,
        None => cfg.mode.permission_mode(),
    });
    // The person's MCP tools in an unattended role: lookups run, writes are refused. dontAsk would
    // refuse them all; auto's classifier would judge a sent mail or a changed Drive file with
    // nobody watching, and those can't be taken back. A worker's are left to its mode.
    if user_mcp && unattended {
        policy.gate_user_mcp = Some(true);
    }
    // Reads need nobody's yes, in any mode (Luke 12/22: "All the read access should be allowed").
    policy.allow_reads = Some(true);
    // Captain is left out: it hands looking things up to a task (Luke 12/22).
    if role != RunRole::Captain {
        add_tool(&mut policy, "WebFetch");
        add_tool(&mut policy, "WebSearch");
    }
    policy
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    struct Proxy;
    impl McpServerSource for Proxy {
        fn servers_for(&self, _: RunRole, token: &str) -> Map<String, Value> {
            let mut m = Map::new();
            m.insert(
                "jira".into(),
                serde_json::json!({ "url": format!("http://x/{token}") }),
            );
            m.insert("both".into(), serde_json::json!({ "url": "proxy" }));
            m
        }
        fn auto_approve_for(&self, _: &[String]) -> BTreeMap<String, Vec<String>> {
            BTreeMap::from([("jira".to_owned(), vec!["search".to_owned()])])
        }
    }

    #[test]
    fn servers_per_role_with_secrets_and_proxy() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("secrets")).unwrap();
        std::fs::write(home.path().join("secrets/tok"), "s3cret\n").unwrap();
        std::fs::write(
            home.path().join("config.json"),
            r#"{"agents":{"loadUserSettings":true},"mcp":{"servers":{
                "gh":{"command":"gh-mcp","env":{"TOKEN":"{{secret:tok}}"}},
                "lost":{"url":"{{secret:nope}}"},
                "both":{"url":"config"}},
              "roles":{"worker":["gh","lost","both"]}}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert!(cfg.errors.is_empty(), "{:?}", cfg.errors);
        let proxy: Arc<dyn McpServerSource> = Arc::new(Proxy);
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Worker,
            "T",
            Some(&proxy),
            false,
        );
        let s = p.mcp_servers.unwrap();
        assert_eq!(s["gh"]["env"]["TOKEN"], "s3cret");
        assert!(!s.contains_key("lost"));
        assert_eq!(s["both"]["url"], "config");
        assert_eq!(s["jira"]["url"], "http://x/T");
        let a = p.mcp_auto_approve.unwrap();
        assert_eq!(a["gh"], AutoApprove::All(true));
        assert_eq!(a["jira"], AutoApprove::Tools(vec!["search".into()]));
        assert_eq!(p.load_user_settings, Some(true));
        assert_eq!(p.permission_mode, Some(PermissionMode::Auto));

        // A trial variant gets none of them (§21.2).
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Worker,
            "T",
            Some(&proxy),
            true,
        );
        assert!(p.mcp_servers.is_none() && p.mcp_auto_approve.is_none());

        // Another role gets none of them.
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Leader,
            "T",
            None,
            false,
        );
        assert!(p.mcp_servers.is_none());
    }

    #[test]
    fn unknown_servers_in_roles_drop_the_section() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.json"),
            r#"{"mcp":{"servers":{},"roles":{"worker":["ghost"]}}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert_eq!(cfg.errors.len(), 1);
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Worker,
            "T",
            None,
            false,
        );
        assert!(p.mcp_servers.is_none());
        assert_eq!(p.load_user_settings, Some(true));
    }

    #[test]
    fn every_role_defaults_to_auto_and_accept_edits_restores_the_old_split() {
        let home = tempfile::tempdir().unwrap();
        let run = |cfg: &AgentConfig, mode| {
            let p = RunPolicy {
                permission_mode: mode,
                ..RunPolicy::default()
            };
            apply(p, cfg, home.path(), RunRole::Worker, "T", None, false).permission_mode
        };
        let cfg = AgentConfig::load(home.path());
        assert_eq!(run(&cfg, None), Some(PermissionMode::Auto));
        assert_eq!(
            run(&cfg, Some(PermissionMode::DontAsk)),
            Some(PermissionMode::Auto)
        );
        assert_eq!(
            run(&cfg, Some(PermissionMode::Plan)),
            Some(PermissionMode::Plan)
        );

        std::fs::write(
            home.path().join("config.json"),
            r#"{"agents":{"permissionMode":"acceptEdits"}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert!(cfg.errors.is_empty(), "{:?}", cfg.errors);
        assert_eq!(run(&cfg, None), Some(PermissionMode::AcceptEdits));
        assert_eq!(
            run(&cfg, Some(PermissionMode::DontAsk)),
            Some(PermissionMode::DontAsk)
        );

        // A typo is reported and never gives agents more than the file may have asked for.
        for broken in [
            r#"{"agents":{"permissionMode":"yolo"}}"#,
            r#"{"agents":{"permissionMode":"acceptEdits"},}"#,
            "[]",
        ] {
            std::fs::write(home.path().join("config.json"), broken).unwrap();
            let cfg = AgentConfig::load(home.path());
            assert_eq!(cfg.errors.len(), 1, "{broken}");
            assert_eq!(run(&cfg, None), Some(PermissionMode::AcceptEdits));
        }
    }

    #[test]
    fn user_skills_and_mcp_load_by_default_and_switch_off() {
        let home = tempfile::tempdir().unwrap();
        let captain = || RunPolicy {
            allowed_tools: Some(vec!["Bash".into()]),
            allow_rules: Some(vec!["Read".into()]),
            permission_mode: Some(PermissionMode::DontAsk),
            no_user_mcp: Some(true),
            ..RunPolicy::default()
        };
        let cfg = AgentConfig::load(home.path());
        let p = apply(
            captain(),
            &cfg,
            home.path(),
            RunRole::Captain,
            "T",
            None,
            false,
        );
        assert_eq!(p.load_user_settings, Some(true));
        assert_eq!(p.no_user_mcp, Some(false));
        assert_eq!(p.claude_ai_connectors, Some(true));
        assert_eq!(p.allowed_tools.unwrap(), ["Bash", "Skill", "ToolSearch"]);
        assert_eq!(p.permission_mode, Some(PermissionMode::Auto));
        assert_eq!(
            p.gate_user_mcp,
            Some(true),
            "auto keeps the MCP write guard"
        );

        // Auto mode's classifier judges a worker's MCP calls: no blanket allow.
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Worker,
            "T",
            None,
            false,
        );
        assert_eq!(p.no_user_mcp, Some(false));
        assert_eq!(p.gate_user_mcp, None);

        // A role with a fixed tool list can look at the web; none gets a tool that edits.
        let p = apply(
            captain(),
            &cfg,
            home.path(),
            RunRole::Verifier,
            "T",
            None,
            false,
        );
        assert_eq!(p.allow_reads, Some(true));
        assert_eq!(
            p.allowed_tools.unwrap(),
            ["Bash", "Skill", "ToolSearch", "WebFetch", "WebSearch"]
        );

        // A trial variant keeps the skills but not the tools that reach outside.
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Worker,
            "T",
            None,
            true,
        );
        assert_eq!(p.no_user_mcp, Some(true));
        assert_eq!(p.claude_ai_connectors, Some(false));
        assert_eq!(p.gate_user_mcp, None);

        std::fs::write(
            home.path().join("config.json"),
            r#"{"agents":{"loadUserSettings":false,"userMcp":false}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert!(cfg.errors.is_empty(), "{:?}", cfg.errors);
        let p = apply(
            captain(),
            &cfg,
            home.path(),
            RunRole::Captain,
            "T",
            None,
            false,
        );
        assert_eq!(p.load_user_settings, Some(false));
        assert_eq!(p.no_user_mcp, Some(true));
        assert_eq!(p.claude_ai_connectors, Some(false));
        assert_eq!(p.allowed_tools.unwrap(), ["Bash"]);
        assert_eq!(p.gate_user_mcp, None);
    }

    #[test]
    fn a_broken_file_does_not_hand_agents_the_mcp_servers_it_kept_from_them() {
        let home = tempfile::tempdir().unwrap();
        let read = |config: &str| {
            std::fs::write(home.path().join("config.json"), config).unwrap();
            let cfg = AgentConfig::load(home.path());
            assert_eq!(cfg.errors.len(), 1, "{config}");
            (cfg.load_user_settings, cfg.user_mcp)
        };
        assert_eq!(read(r#"{"agents":{"userMcp":false},}"#), (true, false));
        assert_eq!(
            read(r#"{"agents":{"loadUserSettings":false,"workerLimits":"no"}}"#),
            (false, true)
        );
        assert_eq!(read(r#"{"git":{},}"#), (true, true));
    }

    #[test]
    fn workers_keep_the_whole_sandbox_only_when_asked_or_without_auto_mode() {
        let home = tempfile::tempdir().unwrap();
        let confine = |config: Option<&str>| {
            if let Some(c) = config {
                std::fs::write(home.path().join("config.json"), c).unwrap();
            }
            let cfg = AgentConfig::load(home.path());
            let p = RunPolicy::default();
            cfg.worker_confine(&apply(
                p,
                &cfg,
                home.path(),
                RunRole::Worker,
                "T",
                None,
                false,
            ))
        };
        assert_eq!(confine(None), Some(Confine::Nothing));
        assert!(AgentConfig::load(home.path()).frees_checks());
        assert_eq!(
            confine(Some(r#"{"agents":{"workerLimits":"personal"}}"#)),
            Some(Confine::Personal)
        );
        assert!(!AgentConfig::load(home.path()).frees_checks());
        for kept in [
            r#"{"agents":{"workerLimits":"sandbox"}}"#,
            r#"{"agents":{"permissionMode":"acceptEdits"}}"#,
            r#"{"agents":{"workerLimits":"none"}}"#,
            r#"{"agents":{"workerLimits":"auto"},}"#,
        ] {
            assert_eq!(confine(Some(kept)), None, "{kept}");
            assert!(!AgentConfig::load(home.path()).frees_checks(), "{kept}");
        }
    }
}
