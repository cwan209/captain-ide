//! Codex's signals as neutral events (0.180.0). Its hooks have the names and payloads of Claude's,
//! so Claude's translator reads them; here is what differs.

use std::path::Path;

use serde_json::Value;

use super::{price, screen, session_log};
use crate::claude_code::translate::Translator;
use crate::types::{
    AgentEvent, BlockedKind, ErrorKind, RawSignal, Ref, RefKind, RunContext, RunState,
    SessionSource, ToolStep, ToolTalk, UsageSource,
};

/// How Codex names the tool that changes files.
const PATCH: &str = "apply_patch";
/// How everything else here calls it.
const EDIT: &str = "Edit";

/// Codex tries a request this often before it gives the turn up, unless the person's config sets
/// fewer: its log has that failure ([`session_log::failed`]).
const TRIES: u64 = 6;

/// Context windows (its model pages, 12/2026).
const WINDOWS: [(&str, u64); 2] = [("gpt-6.3-astra", 272_000), ("gpt-6.2-sol", 500_000)];

pub(super) fn translate(
    claude: &Translator,
    raw: &RawSignal,
    ctx: &RunContext<'_>,
) -> Vec<AgentEvent> {
    match raw {
        RawSignal::Hook { name, data } if name == "PostModelRequest" => model_request(data),
        RawSignal::Hook { name, data } => {
            let mut events = claude.translate(raw, ctx);
            if name == "PostToolUse" {
                for event in &mut events {
                    tool_call(event, data);
                }
            }
            events
        }
        RawSignal::Screen(probe) => on_screen(probe, ctx).into_iter().collect(),
        // A log read a moment after the turn ended tells what is known.
        RawSignal::Log(log) if ctx.state == RunState::Working => session_log::failed(log)
            .as_deref()
            .map(gave_up)
            .into_iter()
            .collect(),
        RawSignal::Log(_) | RawSignal::Stream { .. } => Vec::new(),
    }
}

/// Without a first message Codex opens its session, and tells the hook, only with the first one
/// that comes: until then the free prompt is the sign that it is up.
fn on_screen(probe: &crate::types::ScreenProbe, ctx: &RunContext<'_>) -> Option<AgentEvent> {
    if let Some(asked) = screen::start_dialog(probe) {
        return Some(AgentEvent::Blocked {
            kind: BlockedKind::StartDialog,
            detail: Some(asked.to_owned()),
        });
    }
    let up = ctx.state == RunState::Starting
        && ctx.plan.idle_at_start
        && screen::is_at_input_prompt(probe);
    up.then(|| AgentEvent::SessionStarted {
        session_ref: ctx.plan.session_ref.clone(),
        source: SessionSource::Startup,
    })
}

/// The files a patch changes, as it names them.
fn patched(data: &Value) -> Vec<&str> {
    let patch = data["tool_input"]["command"].as_str().unwrap_or_default();
    let named = |l| {
        ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
            .iter()
            .find_map(|mark| str::strip_prefix(l, *mark))
    };
    patch.lines().filter_map(named).map(str::trim).collect()
}

/// Codex says nothing of how a command ended: its output alone must not pass for a success.
fn tool_call(event: &mut AgentEvent, data: &Value) {
    let AgentEvent::ToolCall {
        name,
        summary,
        ok,
        refs,
        ..
    } = event
    else {
        return;
    };
    if name == "Bash" {
        *ok = None;
    }
    if name == PATCH {
        let files = patched(data);
        let cwd = Path::new(data["cwd"].as_str().unwrap_or_default());
        EDIT.clone_into(name);
        *summary = format!("{EDIT}: {}", files.join(", "));
        *refs = Some(
            files
                .iter()
                .map(|f| Ref {
                    kind: RefKind::File,
                    value: cwd.join(f).to_string_lossy().into_owned(),
                })
                .collect(),
        );
    }
}

/// Codex has no hook for a turn that failed, only this one for each request to the model.
fn model_request(data: &Value) -> Vec<AgentEvent> {
    // A subagent's context and errors are its own.
    if data["agent_id"].is_string() || data["thread_id"] != data["session_id"] {
        return Vec::new();
    }
    let event = match data["status"].as_str() {
        Some("completed") => context(data),
        Some("failed") => failure(data),
        // Stopped for a new message, or by the person.
        _ => None,
    };
    event.into_iter().collect()
}

/// What a request cost, a subagent's too.
pub(super) fn cost(raw: &RawSignal) -> Option<f64> {
    match raw {
        RawSignal::Hook { name, data } if name == "PostModelRequest" => {
            price::usd(data["model"].as_str()?, &data["token_usage"])
        }
        _ => None,
    }
}

pub(super) const fn spent(total: f64) -> AgentEvent {
    AgentEvent::Usage {
        source: UsageSource::Stream,
        estimate: true,
        cost_usd: Some(total),
        tokens_in: None,
        tokens_out: None,
        ctx_tokens: None,
        ctx_window: None,
        ctx_pct: None,
    }
}

fn context(data: &Value) -> Option<AgentEvent> {
    let usage = &data["token_usage"];
    let tokens = usage["input_tokens"].as_u64()? + usage["output_tokens"].as_u64().unwrap_or(0);
    let model = data["model"].as_str().unwrap_or_default();
    let window = WINDOWS.iter().find(|(m, _)| *m == model).map(|(_, w)| *w);
    #[allow(clippy::cast_precision_loss)]
    let pct = window.map(|w| ((tokens as f64 / w as f64) * 1000.0).round() / 10.0);
    Some(AgentEvent::Usage {
        source: UsageSource::Stream,
        estimate: false,
        cost_usd: None,
        tokens_in: None,
        tokens_out: None,
        ctx_tokens: Some(tokens),
        ctx_window: window,
        ctx_pct: pct.map(|p| p.min(100.0)),
    })
}

const BUSY: [&str; 6] = [
    "high demand",
    "status 5",
    "stream disconnected",
    "error sending request",
    "timed out",
    "timeout",
];

/// A request that failed for good, unless Codex tries it again.
fn failure(data: &Value) -> Option<AgentEvent> {
    let said = data["error"].as_str().unwrap_or("the request failed");
    let low = said.to_lowercase();
    let retried = BUSY.iter().any(|w| low.contains(w)) || low.contains("unexpected status");
    let again = retried && data["attempt_number"].as_u64().is_some_and(|n| n < TRIES);
    (!again).then(|| gave_up(said))
}

fn gave_up(said: &str) -> AgentEvent {
    let low = said.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    let busy = has(&BUSY);
    let kind = if busy {
        ErrorKind::Api
    } else if has(&["status 401", "sign in again", "log in again"]) {
        ErrorKind::Auth
    } else if low.contains("model") && has(&["not supported", "does not exist", "not found"]) {
        ErrorKind::Model
    } else {
        // Also a used-up limit: a rate limit would hold back every agent, Claude's too.
        ErrorKind::Other
    };
    AgentEvent::Error {
        kind,
        message: format!("Codex: {said}"),
        retryable: busy,
    }
}

/// A call that starts or ends, from the hooks: Codex has no stream to read it from.
pub(super) fn tool_talk(raw: &RawSignal) -> Option<ToolTalk> {
    let RawSignal::Hook { name, data } = raw else {
        return None;
    };
    let id = data["tool_use_id"].as_str()?.to_owned();
    let tool = data["tool_name"].as_str().unwrap_or("?");
    match name.as_str() {
        "PreToolUse" => {
            let what = data["tool_input"]["command"].as_str().unwrap_or_default();
            let what = format!("{tool}: {what}");
            Some(ToolTalk::Starts { id, what })
        }
        "PostToolUse" => Some(ToolTalk::Ends {
            id,
            result: data["tool_response"].to_string(),
        }),
        _ => None,
    }
}

/// As Claude's, but for how tests ended, which Codex does not say.
pub(super) fn tool_step(raw: &RawSignal) -> Option<ToolStep> {
    if let RawSignal::Hook { name, data } = raw
        && name == "PostToolUse"
        && data["tool_name"] == PATCH
    {
        let prose = |f: &&str| crate::claude_code::activity::is_prose(f);
        let files = patched(data);
        return Some(if files.iter().all(prose) {
            ToolStep::Other
        } else {
            ToolStep::Edit
        });
    }
    crate::claude_code::activity::tool_step(raw).map(|step| match step {
        ToolStep::TestsPass => ToolStep::Other,
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_is_heard_when_it_starts_and_when_it_ends() {
        let hook = |name: &str| RawSignal::Hook {
            name: name.to_owned(),
            data: json!({
                "tool_use_id": "c1", "tool_name": "Bash",
                "tool_input": {"command": "make test"}, "tool_response": "ok",
            }),
        };
        let (id, what) = ("c1".to_owned(), "Bash: make test".to_owned());
        assert_eq!(
            tool_talk(&hook("PreToolUse")),
            Some(ToolTalk::Starts { id, what })
        );
        let (id, result) = ("c1".to_owned(), "\"ok\"".to_owned());
        assert_eq!(
            tool_talk(&hook("PostToolUse")),
            Some(ToolTalk::Ends { id, result })
        );
        assert_eq!(tool_talk(&hook("Stop")), None);
    }
}
