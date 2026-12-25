//! `system.status`, `system.whoami` and the test-only `system.clockAdvance`. The worktree and
//! orphan methods (`system.repos`, `system.orphans`, `system.removeOrphans`) belong to git/runs.

use std::sync::Arc;

use captain_core::RunRole;
use captain_protocol::{Api, CaptainError, ErrorCode, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};

use crate::clock::parse_duration;
use crate::domain::{Call, Domain, Registry};
use crate::domains::tasks::role_models::chosen;
use crate::permissions::role_name;
use crate::runtime::{Phase, Runtime};

/// What agents may start or create (TECH_DESIGN §10.4). Enforcement lives with run.start and
/// task.create; whoami reports the values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLimits {
    pub spawns_per_minute: u32,
    pub max_tree_depth: u32,
    pub max_children_per_agent: u32,
}

impl Default for AgentLimits {
    fn default() -> Self {
        Self {
            spawns_per_minute: 6,
            max_tree_depth: 4,
            max_children_per_agent: 8,
        }
    }
}

#[derive(Debug)]
pub struct System {
    pub limits: AgentLimits,
}

#[derive(Debug, Deserialize)]
pub struct Empty {}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub protocol: &'static str,
    pub build_hash: String,
    pub daemon_epoch: u64,
    pub phase: Phase,
    pub pid: u32,
    pub started_at: String,
    pub live_runs: usize,
    /// 1.28.0: the model of a run whose task and request name none, so a client can show what a
    /// node without a model will run with (desktop plan tree, 12/20).
    pub default_model: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhoAmI {
    pub actor: String,
    pub kind: &'static str,
    pub run_id: Option<String>,
    pub task_id: Option<String>,
    pub scope_root_id: Option<String>,
    pub allowed_methods: Vec<String>,
    pub limits: AgentLimits,
}

#[derive(Debug, Deserialize)]
pub struct ClockAdvance {
    pub by: String,
}

#[derive(Debug, Serialize)]
pub struct Now {
    pub now: String,
}

impl Domain for System {
    fn name(&self) -> &'static str {
        "system"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.sync("system.status", |_: Empty, call: &Call| {
            Ok(status(&call.rt))
        })?;
        let limits = self.limits;
        reg.sync("system.whoami", move |_: Empty, call: &Call| {
            let api = Api::get()?;
            let c = &call.caller;
            Ok(WhoAmI {
                actor: c.actor.clone(),
                kind: role_name(c.kind),
                run_id: c.run.as_ref().map(|r| r.id.clone()),
                task_id: c.run.as_ref().and_then(|r| r.task_id.clone()),
                scope_root_id: None,
                allowed_methods: api
                    .methods()
                    .filter(|(_, m)| m.perm.contains_key(&c.kind))
                    .map(|(n, _)| n.to_owned())
                    .collect(),
                limits,
            })
        })?;
        reg.test_only(
            "system.clockAdvance",
            |p: ClockAdvance, call: Call| async move {
                let ms = parse_duration(&p.by).ok_or_else(|| {
                    CaptainError::new(
                        ErrorCode::Validation,
                        "by: a duration such as 90s, 5m or 1h",
                    )
                })?;
                call.rt.clock.advance(ms);
                Ok(Now {
                    now: call.rt.clock.now_iso(),
                })
            },
        )
    }
}

#[must_use]
pub fn status(rt: &Runtime) -> Status {
    Status {
        protocol: PROTOCOL_VERSION,
        build_hash: rt.config.build_hash.clone(),
        daemon_epoch: rt.epoch(),
        phase: rt.phase(),
        pid: std::process::id(),
        started_at: rt.started_at.clone(),
        live_runs: rt.runs().live_count(),
        // What a task without a model of its own runs on: the person may have chosen it.
        default_model: chosen(&rt.config, rt.programs.last(), RunRole::Worker)
            .unwrap_or_else(|| rt.config.default_model.clone()),
    }
}
