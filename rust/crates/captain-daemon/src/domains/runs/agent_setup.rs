//! What agents get from `~/.captain/config.json` (§15, TS `agentConfig.ts` `agentSetupFor` and
//! the `agentSetup` closure of `lifecycle/startup.ts`): MCP servers per role, with
//! `{{secret:name}}` filled from `~/.captain/secrets`, whether the person's own Claude settings
//! load, and the connectors' proxy servers (plugged in by the connectors domain).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use captain_adapters::{AutoApprove, PermissionMode, RunPolicy};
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
    permission_mode: Option<AgentMode>,
}

/// `agents.permissionMode`: how a run whose role sets no mode of its own (a worker, a trial
/// variant) handles a call no rule covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentMode {
    /// Claude's classifier decides and a block goes back to the agent, so far fewer calls wait
    /// in Needs you (Luke 12/20: "所有任务都弄成 Auto Mode").
    #[default]
    Auto,
    /// Every such call asks the person in Needs you (the behaviour before 12/20).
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
#[derive(Debug, Clone, Default)]
pub struct AgentConfig {
    mcp: Option<McpSection>,
    load_user_settings: bool,
    mode: AgentMode,
    pub errors: Vec<String>,
}

const ROLES: [&str; 4] = ["captain", "leader", "worker", "verifier"];

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl AgentConfig {
    /// `config.json` in `home`; a missing file or a bad section is left out (and reported).
    #[must_use]
    pub fn load(home: &Path) -> Self {
        let mut out = Self::default();
        let Ok(raw) = std::fs::read_to_string(home.join("config.json")) else {
            return out;
        };
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) else {
            // workspace_config reports a file that is not a JSON object.
            return out;
        };
        if let Some(v) = obj.get("agents") {
            match serde_json::from_value::<AgentsSection>(v.clone()) {
                Ok(a) => {
                    out.load_user_settings = a.load_user_settings == Some(true);
                    out.mode = a.permission_mode.unwrap_or_default();
                }
                Err(e) => out
                    .errors
                    .push(format!("config.json: ignoring \"agents\": {e}")),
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
) -> RunPolicy {
    let mut servers: Map<String, Value> = Map::new();
    let mut auto: BTreeMap<String, AutoApprove> = BTreeMap::new();
    if let Some(p) = proxy {
        let via = p.servers_for(role, run_token);
        let names: Vec<String> = via.keys().cloned().collect();
        for (n, tools) in p.auto_approve_for(&names) {
            auto.insert(n, AutoApprove::Tools(tools));
        }
        servers.extend(via);
    }
    if let Some(m) = &cfg.mcp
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
    // Captain, leaders and verifiers run in dontAsk: they never ask, and auto would only add a
    // classifier that can approve what their lock refuses (an unapproved connector tool).
    if policy.permission_mode.is_none() {
        policy.permission_mode = Some(cfg.mode.permission_mode());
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

        // Another role gets none of them.
        let p = apply(
            RunPolicy::default(),
            &cfg,
            home.path(),
            RunRole::Leader,
            "T",
            None,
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
        );
        assert!(p.mcp_servers.is_none());
        assert_eq!(p.load_user_settings, Some(false));
    }

    #[test]
    fn permission_mode_defaults_to_auto_and_never_overrides_a_role() {
        let home = tempfile::tempdir().unwrap();
        let run = |cfg: &AgentConfig, mode| {
            let p = RunPolicy {
                permission_mode: mode,
                ..RunPolicy::default()
            };
            apply(p, cfg, home.path(), RunRole::Worker, "T", None).permission_mode
        };
        let cfg = AgentConfig::load(home.path());
        assert_eq!(run(&cfg, None), Some(PermissionMode::Auto));
        assert_eq!(
            run(&cfg, Some(PermissionMode::DontAsk)),
            Some(PermissionMode::DontAsk)
        );

        std::fs::write(
            home.path().join("config.json"),
            r#"{"agents":{"permissionMode":"acceptEdits"}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert!(cfg.errors.is_empty(), "{:?}", cfg.errors);
        assert_eq!(run(&cfg, None), Some(PermissionMode::AcceptEdits));

        // A typo drops the section (reported) and keeps the default.
        std::fs::write(
            home.path().join("config.json"),
            r#"{"agents":{"permissionMode":"yolo"}}"#,
        )
        .unwrap();
        let cfg = AgentConfig::load(home.path());
        assert_eq!(cfg.errors.len(), 1);
        assert_eq!(run(&cfg, None), Some(PermissionMode::Auto));
    }
}
