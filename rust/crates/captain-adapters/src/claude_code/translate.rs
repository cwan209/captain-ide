//! Native signals → neutral events. Hooks fire for interactive and headless runs alike, so hooks
//! are the lifecycle source everywhere; the headless stream adds only what hooks lack
//! (intermediate assistant text, exact cost). Translating lifecycle from both would double every
//! `turn_ended`.
//!
//! Payloads are checked as loosely as the TS zod schemas: a non-object payload, or a declared
//! field of the wrong type, drops that one event; an unknown field never does.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use regex::Regex;
use serde_json::{Map, Value};

use super::approval::approval_body;
use super::screen::{is_trust_dialog, start_dialog};
use super::tool_summary::{Summary, summarize_tool, summarize_tool_failure};
use crate::text::fnv1a;
use crate::types::{
    AgentEvent, BlockedKind, ErrorKind, RawSignal, RunContext, RunState, SessionSource, UsageSource,
};

/// `<sandbox_violations> deny network-outbound example.com:443 …` in a refused Bash call's error.
static NETWORK_VIOLATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"deny network-outbound ([^\s]+)").ok());
static RATE_LIMIT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)rate.?limit|429|overloaded").ok());
static AUTH: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)auth|401|403|login").ok());
static API: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)api|5\d\d").ok());
static SERVER_STATUS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b5\d\d\b").ok());
static NETWORK_ACCESS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)network access").ok());

/// How Claude's terminal words a model it cannot use, whatever type the hook gives the error.
const UNKNOWN_MODEL: &str = "issue with the selected model";

fn matches(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|r| r.is_match(text))
}

/// A headless run has no statusLine, so its context use comes from the stream (#182).
#[derive(Debug, Default, Clone)]
struct StreamContext {
    model: Option<String>,
    tokens: Option<u64>,
    window: Option<u64>,
}

#[derive(Debug, Default)]
struct PerRun {
    /// The last host the sandbox refused, until Claude's network prompt names none.
    refused_host: Option<String>,
    stream: Option<StreamContext>,
}

#[derive(Debug, Default)]
pub struct Translator {
    runs: Mutex<HashMap<String, PerRun>>,
}

/// A loosely checked object: `None` (drop the event) when the payload isn't one.
struct Obj<'a>(&'a Map<String, Value>);

impl<'a> Obj<'a> {
    fn of(v: &'a Value) -> Option<Self> {
        v.as_object().map(Obj)
    }
    fn raw(&self, k: &str) -> Option<&'a Value> {
        self.0.get(k)
    }
    /// Optional string: absent is fine, another type fails the payload.
    fn opt_str(&self, k: &str) -> Result<Option<&'a str>, ()> {
        match self.0.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(()),
        }
    }
    /// String with a fallback for anything else (zod `.catch`).
    fn str_or(&self, k: &str, fallback: &'a str) -> &'a str {
        self.0.get(k).and_then(Value::as_str).unwrap_or(fallback)
    }
    fn opt_bool(&self, k: &str) -> Result<Option<bool>, ()> {
        match self.0.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(()),
        }
    }
    fn session(&self) -> Result<Option<&'a str>, ()> {
        self.opt_str("session_id")
    }
}

fn call_key(run_id: &str, tool: &str, input: Option<&Value>) -> String {
    let json = input.map_or_else(|| "null".to_owned(), Value::to_string);
    format!("{run_id}:{tool}:{}", fnv1a(&json))
}

fn answers_of(run_id: &str, tool: &str, input: Option<&Value>, id: Option<&str>) -> Vec<String> {
    let key = call_key(run_id, tool, input);
    match id {
        None => vec![key],
        Some(id) => vec![key, id.to_owned()],
    }
}

fn tool_call(name: &str, answers: Vec<String>, s: Summary) -> AgentEvent {
    AgentEvent::ToolCall {
        name: name.to_owned(),
        answers: Some(answers),
        summary: s.summary,
        ok: s.ok,
        refs: s.refs,
        opened_pr: s.opened_pr,
    }
}

fn session_source(v: Option<&Value>) -> SessionSource {
    v.cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or(SessionSource::Startup)
}

impl Translator {
    pub fn forget(&self, run_id: &str) {
        self.lock().remove(run_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, PerRun>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn translate(&self, raw: &RawSignal, ctx: &RunContext<'_>) -> Vec<AgentEvent> {
        match raw {
            RawSignal::Hook { name, data } => self.hook(name, data, ctx).unwrap_or_default(),
            RawSignal::Log(_) => Vec::new(),
            RawSignal::Stream { data } => self.stream(data, ctx.run_id).unwrap_or_default(),
            RawSignal::Screen(probe) => {
                if is_trust_dialog(probe) {
                    vec![AgentEvent::Blocked {
                        kind: BlockedKind::WorkspaceTrust,
                        detail: Some(ctx.plan.cwd.clone()),
                    }]
                } else {
                    let asks = start_dialog(probe).map(|asked| AgentEvent::Blocked {
                        kind: BlockedKind::StartDialog,
                        detail: Some(asked),
                    });
                    asks.into_iter().collect()
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn hook(&self, name: &str, data: &Value, ctx: &RunContext<'_>) -> Option<Vec<AgentEvent>> {
        if name == "SessionEnd" {
            // Even a payload that doesn't parse ends the session.
            let reason =
                Obj::of(data).and_then(|o| o.opt_str("reason").ok().flatten().map(str::to_owned));
            let reason = if Obj::of(data).is_some_and(|o| o.session().is_err()) {
                None
            } else {
                reason
            };
            return Some(vec![AgentEvent::SessionEnded { reason }]);
        }
        let o = Obj::of(data)?;
        o.session().ok()?;
        let run = ctx.run_id;
        Some(match name {
            "SessionStart" => vec![AgentEvent::SessionStarted {
                session_ref: o
                    .session()
                    .ok()
                    .flatten()
                    .map_or_else(|| ctx.plan.session_ref.clone(), str::to_owned),
                source: session_source(o.raw("source")),
            }],
            "UserPromptSubmit" => {
                // A message delivered while the agent works joins the current turn.
                let mid_turn = matches!(ctx.state, RunState::Working | RunState::WaitingPermission);
                let input = AgentEvent::UserInput {
                    text: super::recall::unwrap_paste(o.str_or("prompt", "")),
                    msg_id: None,
                    mid_turn,
                    origin: None,
                };
                if mid_turn {
                    vec![input]
                } else {
                    vec![AgentEvent::TurnStarted, input]
                }
            }
            "PostToolUse" => {
                let tool = o.str_or("tool_name", "unknown");
                let id = o.opt_str("tool_use_id").ok()?;
                let input = o.raw("tool_input");
                let s = summarize_tool(tool, input, o.raw("tool_response"));
                vec![tool_call(tool, answers_of(run, tool, input, id), s)]
            }
            "PostToolUseFailure" => {
                let tool = o.str_or("tool_name", "unknown");
                let id = o.opt_str("tool_use_id").ok()?;
                o.opt_bool("is_interrupt").ok()?;
                let input = o.raw("tool_input");
                let error = o.str_or("error", "");
                if let Some(host) = NETWORK_VIOLATION
                    .as_ref()
                    .and_then(|re| re.captures(error))
                    .and_then(|c| c.get(1))
                {
                    self.lock().entry(run.to_owned()).or_default().refused_host =
                        Some(host.as_str().to_owned());
                }
                let s = summarize_tool_failure(tool, input, error);
                vec![tool_call(tool, answers_of(run, tool, input, id), s)]
            }
            "PermissionRequest" => {
                let tool = o.str_or("tool_name", "unknown");
                let id = o.opt_str("tool_use_id").ok()?;
                let input = o.raw("tool_input");
                let summary = summarize_tool(tool, input, None).summary;
                vec![AgentEvent::NeedsApproval {
                    // Recorded PermissionRequest payloads have no tool_use_id: tool + input tells
                    // requests apart well enough to route each decision to its waiting hook.
                    request_id: id.map_or_else(|| call_key(run, tool, input), str::to_owned),
                    tool: tool.to_owned(),
                    detail: approval_body(tool, input, &summary),
                }]
            }
            "Stop" => {
                let last = o.opt_str("last_assistant_message").ok()?;
                o.opt_bool("stop_hook_active").ok()?;
                let background = match o.0.get("background_tasks") {
                    None => false,
                    Some(Value::Array(a)) => !a.is_empty(),
                    Some(_) => return None,
                };
                // Idle, not finished: background tasks keep working after the turn.
                vec![AgentEvent::TurnEnded {
                    last_message: last.map(str::to_owned),
                    background_work: background,
                }]
            }
            "StopFailure" => vec![stop_failure(&o)?],
            "Interrupt" => vec![AgentEvent::Interrupted],
            "statusline" => statusline(&o)?,
            "Notification" => {
                // A host the sandbox refused is not a PermissionRequest: Claude only notifies,
                // ~6 s after the turn, and draws its own prompt (Mac mini 12/17).
                let kind = o.opt_str("notification_type").ok()?;
                let message = o.str_or("message", "");
                if kind != Some("permission_prompt") || !matches(&NETWORK_ACCESS, message) {
                    return Some(Vec::new());
                }
                let host = self.lock().get_mut(run).and_then(|r| r.refused_host.take());
                vec![AgentEvent::Blocked {
                    kind: BlockedKind::Network,
                    detail: host,
                }]
            }
            // Anything newer: kept in the run log, no neutral meaning yet.
            _ => Vec::new(),
        })
    }

    fn stream(&self, data: &Value, run_id: &str) -> Option<Vec<AgentEvent>> {
        let o = Obj::of(data)?;
        match o.0.get("type").and_then(Value::as_str) {
            Some("assistant") => self.assistant(&o, run_id),
            Some("result") => self.result(&o, run_id),
            _ => None,
        }
    }

    fn assistant(&self, o: &Obj<'_>, run_id: &str) -> Option<Vec<AgentEvent>> {
        let parent = match o.0.get("parent_tool_use_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s),
            Some(_) => return None,
        };
        let msg = Obj::of(o.0.get("message")?)?;
        msg.opt_str("model").ok()?;
        let content = msg.0.get("content")?.as_array()?;
        let mut out = Vec::new();
        for block in content {
            let b = Obj::of(block)?;
            let t = b.0.get("type")?.as_str()?;
            if t == "text"
                && let Some(text) = b.0.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                out.push(AgentEvent::AssistantText {
                    text: text.to_owned(),
                });
            }
        }
        let usage = match msg.0.get("usage") {
            None => None,
            Some(u) => Some(Obj::of(u)?),
        };
        let num = |k: &str| -> Result<Option<f64>, ()> {
            match usage.as_ref().and_then(|u| u.0.get(k)) {
                None => Ok(None),
                Some(v) => v.as_f64().filter(|n| *n >= 0.0).map(Some).ok_or(()),
            }
        };
        let input = num("input_tokens").ok()?;
        let created = num("cache_creation_input_tokens").ok()?;
        let read = num("cache_read_input_tokens").ok()?;
        // A subagent's usage is its own context, not the run's.
        if parent.is_none()
            && let Some(input) = input
        {
            let mut runs = self.lock();
            let c = runs
                .entry(run_id.to_owned())
                .or_default()
                .stream
                .get_or_insert_with(StreamContext::default);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                c.tokens =
                    Some((input + created.unwrap_or(0.0) + read.unwrap_or(0.0)).round() as u64);
            }
            if let Some(model) = msg.0.get("model").and_then(Value::as_str) {
                c.model = Some(model.to_owned());
            }
            out.extend(context_usage(c));
        }
        Some(out)
    }

    fn result(&self, o: &Obj<'_>, run_id: &str) -> Option<Vec<AgentEvent>> {
        let subtype = o.opt_str("subtype").ok()?;
        let cost = match o.0.get("total_cost_usd") {
            None => None,
            Some(v) => Some(v.as_f64().filter(|n| *n >= 0.0)?),
        };
        let models = match o.0.get("modelUsage") {
            None => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return None,
        };
        let mut windows: Vec<(String, Option<u64>)> = Vec::new();
        for (name, m) in &models {
            let m = Obj::of(m)?;
            let w = match m.0.get("contextWindow") {
                None => None,
                Some(v) => Some(v.as_f64().filter(|n| *n > 0.0)?),
            };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            windows.push((name.clone(), w.map(|w| w as u64)));
        }
        let mut out = Vec::new();
        if let Some(cost) = cost {
            out.push(AgentEvent::Usage {
                source: UsageSource::Stream,
                estimate: false,
                cost_usd: Some(cost),
                tokens_in: None,
                tokens_out: None,
                ctx_tokens: None,
                ctx_window: None,
                ctx_pct: None,
            });
        }
        // `--max-budget-usd` ends the turn with this subtype; the cost above says by how much.
        if subtype == Some("error_max_budget_usd") {
            out.push(AgentEvent::Error {
                kind: ErrorKind::Budget,
                message: "the run reached its budget (--max-budget-usd) and stopped".into(),
                retryable: false,
            });
        }
        let mut runs = self.lock();
        if let Some(c) = runs.get_mut(run_id).and_then(|r| r.stream.as_mut()) {
            // The run's own model; when the stream did not name it, the largest window listed.
            let own = c
                .model
                .as_ref()
                .and_then(|m| windows.iter().find(|(n, _)| n == m))
                .and_then(|(_, w)| *w);
            let window =
                own.unwrap_or_else(|| windows.iter().filter_map(|(_, w)| *w).max().unwrap_or(0));
            if window > 0 && Some(window) != c.window {
                c.window = Some(window);
                out.extend(context_usage(c));
            }
        }
        Some(out)
    }
}

fn context_usage(c: &StreamContext) -> Vec<AgentEvent> {
    let Some(tokens) = c.tokens else {
        return Vec::new();
    };
    #[allow(clippy::cast_precision_loss)]
    let pct = c
        .window
        .map(|w| ((tokens as f64 / w as f64) * 1000.0).round() / 10.0)
        .map(|p| p.min(100.0));
    vec![AgentEvent::Usage {
        source: UsageSource::Stream,
        estimate: false,
        cost_usd: None,
        tokens_in: None,
        tokens_out: None,
        ctx_tokens: Some(tokens),
        ctx_window: c.window,
        ctx_pct: pct,
    }]
}

/// A turn an API error ended. Claude names the error's type in `error` and puts what its terminal
/// shows in `last_assistant_message`; `error_type` and `message` are what older versions sent.
fn stop_failure(o: &Obj<'_>) -> Option<AgentEvent> {
    let old_type = o.opt_str("error_type").ok()?;
    let old_message = o.opt_str("message").ok()?;
    let shown = o.opt_str("last_assistant_message").ok()?;
    let details = o.0.get("error_details").and_then(Value::as_str);
    let error = match o.0.get("error") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(v) => Some(v.to_string()),
        None => None,
    };
    let message = [shown, old_message, details, error.as_deref()]
        .into_iter()
        .flatten()
        .find(|m| !m.trim().is_empty())
        .unwrap_or("null")
        .to_owned();
    let named = match error.as_deref().unwrap_or("") {
        "rate_limit" => Some(ErrorKind::RateLimit),
        "server_error" => Some(ErrorKind::Api),
        "model_not_found" => Some(ErrorKind::Model),
        "authentication_failed"
        | "oauth_org_not_allowed"
        | "account_on_hold"
        | "billing_error"
        | "cloud_credential_error" => Some(ErrorKind::Auth),
        _ => None,
    };
    let text = format!("{} {message}", old_type.unwrap_or(""));
    let kind = named.unwrap_or_else(|| {
        if message.contains(UNKNOWN_MODEL) {
            ErrorKind::Model
        } else if matches(&RATE_LIMIT, &text) {
            ErrorKind::RateLimit
        } else if matches(&AUTH, &text) {
            ErrorKind::Auth
        } else if matches(&API, &text) {
            ErrorKind::Api
        } else {
            ErrorKind::Other
        }
    });
    // `server_error`: overloaded, 5xx, no connection or a dropped one (2.1.357); older versions put
    // the text there. Another name is an error that comes back, though it may say "API Error" too.
    let passes = kind == ErrorKind::Api
        && error
            .as_deref()
            .is_none_or(|e| e == "server_error" || matches(&SERVER_STATUS, e));
    Some(AgentEvent::Error {
        kind,
        message,
        retryable: kind == ErrorKind::RateLimit || passes,
    })
}

/// statusLine input (spike §6). Cost is cumulative for the session.
fn statusline(o: &Obj<'_>) -> Option<Vec<AgentEvent>> {
    let cost = match o.0.get("cost") {
        None => None,
        Some(c) => {
            let c = Obj::of(c)?;
            match c.0.get("total_cost_usd") {
                None => None,
                Some(v) => Some(v.as_f64().filter(|n| *n >= 0.0)?),
            }
        }
    };
    let (mut tokens, mut window, mut pct) = (None, None, None);
    if let Some(cw) = o.0.get("context_window") {
        let cw = Obj::of(cw)?;
        if let Some(v) = cw.0.get("total_input_tokens") {
            tokens = Some(v.as_u64()?);
        }
        if let Some(v) = cw.0.get("context_window_size") {
            window = Some(v.as_u64().filter(|n| *n > 0)?);
        }
        if let Some(v) = cw.0.get("used_percentage") {
            pct = Some(v.as_f64().filter(|n| (0.0..=100.0).contains(n))?);
        }
    }
    let mut out = vec![AgentEvent::Usage {
        source: UsageSource::Statusline,
        estimate: true,
        cost_usd: cost,
        tokens_in: None,
        tokens_out: None,
        ctx_tokens: tokens,
        ctx_window: window,
        ctx_pct: pct,
    }];
    // A shape this does not know costs only the reset time.
    let resets_at =
        o.0.get("rate_limits")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|limits| limits.values())
            .filter(|l| l["used_percentage"].as_f64().is_some_and(|p| p >= 100.0))
            .filter_map(|l| l["resets_at"].as_i64()?.checked_mul(1000))
            .max();
    out.extend(resets_at.map(|resets_at| AgentEvent::LimitUsedUp { resets_at }));
    Some(out)
}
