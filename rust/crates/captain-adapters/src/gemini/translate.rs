//! agy's signals as neutral events (1.6.4). `capi hook --gemini` gives its hooks the shape of
//! Claude's, so Claude's translator reads the calls. The rest is agy's own: no hook tells of a
//! message or of tokens, so `capi` adds the last lines of the session's log to each (`log`).

use std::collections::HashMap;

use serde_json::{Value, json};

use super::log::{self, Reply};
use super::{price, screen};
use crate::claude_code::translate::Translator;
use crate::types::{
    AgentEvent, BlockedKind, ErrorKind, RawSignal, RunContext, RunState, ScreenProbe,
    SessionSource, UsageSource,
};

/// Context window of every model agy offers (its model pages, 12/2026).
const WINDOW: u64 = 1_048_576;

/// What is known of a run so far.
#[derive(Debug, Default)]
pub(super) struct Seen {
    opened: bool,
    /// The last message told.
    message: Option<i64>,
    /// The last answer counted, of the session and of each of its subagents.
    replies: HashMap<String, i64>,
    spent: f64,
}

pub(super) fn translate(
    claude: &Translator,
    seen: &mut Seen,
    raw: &RawSignal,
    ctx: &RunContext<'_>,
) -> Vec<AgentEvent> {
    match raw {
        RawSignal::Hook { name, data } => hook(claude, seen, (name, data), raw, ctx),
        RawSignal::Screen(probe) => on_screen(probe, ctx).into_iter().collect(),
        RawSignal::Log(_) | RawSignal::Stream { .. } => Vec::new(),
    }
}

/// A resumed session runs no hook when it opens, and one without a first message only with the
/// first that comes: until then the free prompt is the sign that it is up.
fn on_screen(probe: &ScreenProbe, ctx: &RunContext<'_>) -> Option<AgentEvent> {
    if let Some(asked) = screen::start_dialog(probe) {
        return Some(AgentEvent::Blocked {
            kind: BlockedKind::StartDialog,
            detail: Some(asked.to_owned()),
        });
    }
    if ctx.state == RunState::Working {
        return screen::is_stopped(probe).then_some(AgentEvent::Interrupted);
    }
    let up = ctx.state == RunState::Starting
        && ctx.plan.idle_at_start
        && screen::is_at_input_prompt(probe);
    up.then(|| opened(&ctx.plan.session_ref, ctx))
}

fn opened(session: &str, ctx: &RunContext<'_>) -> AgentEvent {
    AgentEvent::SessionStarted {
        session_ref: session.to_owned(),
        source: if resumed(ctx) {
            SessionSource::Resume
        } else {
            SessionSource::Startup
        },
    }
}

fn resumed(ctx: &RunContext<'_>) -> bool {
    ctx.plan.args.iter().any(|a| a == "--conversation")
}

fn hook(
    claude: &Translator,
    seen: &mut Seen,
    (name, data): (&str, &Value),
    raw: &RawSignal,
    ctx: &RunContext<'_>,
) -> Vec<AgentEvent> {
    // What a subagent does shows, and costs; its messages and turns are its own.
    let own = !data["agent_id"].is_string();
    let entries = data["log"].as_array().map_or(&[][..], Vec::as_slice);
    let mut out = Vec::new();
    if own && !seen.opened {
        seen.opened = true;
        let session = data["session_id"].as_str();
        out.push(opened(session.unwrap_or(&ctx.plan.session_ref), ctx));
        if resumed(ctx) {
            skip_the_old(seen, entries, data);
        }
    }
    if name == "SessionStart" {
        return out;
    }
    let mut state = ctx.state;
    if own {
        for text in messages(seen, entries) {
            let prompt = RawSignal::Hook {
                name: "UserPromptSubmit".to_owned(),
                data: json!({ "session_id": data["session_id"], "prompt": text }),
            };
            out.extend(claude.translate(&prompt, &RunContext { state, ..*ctx }));
            state = RunState::Working;
        }
    }
    out.extend(usage(seen, entries, data, own));
    match name {
        "PreInvocation" if own && state != RunState::Working => out.push(AgentEvent::TurnStarted),
        "Stop" if own => out.push(ended(data)),
        "PostToolUse" | "PostToolUseFailure" | "PermissionRequest" => {
            out.extend(claude.translate(raw, ctx));
        }
        _ => {}
    }
    out
}

/// A resumed session's log begins with work of earlier runs: only its last message is this one's.
fn skip_the_old(seen: &mut Seen, entries: &[Value], data: &Value) {
    let steps = |of: fn(&Value) -> bool| {
        let all = entries.iter().filter(move |e| of(e));
        all.filter_map(log::step_of).collect::<Vec<_>>()
    };
    let said = steps(|e| log::said(e).is_some());
    seen.message = said.iter().rev().nth(1).copied();
    // The hook before the first answer comes first, so all of these are older.
    if let Some(last) = steps(|e| log::reply(e).is_some()).last() {
        let session = data["session_id"].as_str().unwrap_or_default();
        seen.replies.insert(session.to_owned(), *last);
    }
}

/// The messages that came since the last hook.
fn messages(seen: &mut Seen, entries: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        let (Some(text), Some(step)) = (log::said(entry), log::step_of(entry)) else {
            continue;
        };
        if seen.message.is_none_or(|last| step > last) {
            seen.message = Some(step);
            out.push(text.to_owned());
        }
    }
    out
}

/// What the answers since the last hook used.
fn usage(seen: &mut Seen, entries: &[Value], data: &Value, own: bool) -> Vec<AgentEvent> {
    let session = data["session_id"].as_str().unwrap_or_default();
    let last = seen.replies.entry(session.to_owned()).or_insert(-1);
    let mut new: Vec<Reply> = Vec::new();
    for entry in entries {
        if let (Some(reply), Some(step)) = (log::reply(entry), log::step_of(entry))
            && step > *last
        {
            *last = step;
            new.push(reply);
        }
    }
    let costs: Vec<f64> = new.iter().filter_map(price::usd).collect();
    let mut out = Vec::new();
    if own && let Some(r) = new.last() {
        out.push(used(None, Some(r.input + r.cached + r.output)));
    }
    // Last: whether the numbers are an estimate is what the last of them says.
    if !costs.is_empty() {
        seen.spent += costs.iter().sum::<f64>();
        out.push(used(Some(seen.spent), None));
    }
    out
}

fn used(cost: Option<f64>, context: Option<u64>) -> AgentEvent {
    #[allow(clippy::cast_precision_loss)]
    let pct = context.map(|t| ((t as f64 / WINDOW as f64) * 1000.0).round() / 10.0);
    AgentEvent::Usage {
        source: UsageSource::Stream,
        // The price list's, not a bill.
        estimate: cost.is_some(),
        cost_usd: cost,
        tokens_in: None,
        tokens_out: None,
        ctx_tokens: context,
        ctx_window: context.map(|_| WINDOW),
        ctx_pct: pct.map(|p| p.min(100.0)),
    }
}

fn ended(data: &Value) -> AgentEvent {
    match data["terminationReason"].as_str() {
        Some("ERROR") => failed(data["error"].as_str().unwrap_or("the request failed")),
        Some("USER_CANCELED") => AgentEvent::Interrupted,
        _ => AgentEvent::TurnEnded {
            last_message: data["last_assistant_message"].as_str().map(str::to_owned),
            background_work: data["fullyIdle"] == false,
        },
    }
}

fn failed(said: &str) -> AgentEvent {
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    // The last two: no answer at all. A computer without network cannot even look up the name, and
    // the task waited for the person after the network was back (exploratory, 12/25).
    let busy = has(&[
        "Error 5",
        "UNAVAILABLE",
        "connection",
        "timeout",
        "error sending request",
        "dial tcp",
    ]);
    let kind = if has(&["Error 401", "Error 403", "API key", "sign in"]) {
        ErrorKind::Auth
    } else if has(&["Error 404"]) && has(&["models/"]) {
        ErrorKind::Model
    } else if busy {
        ErrorKind::Api
    } else {
        // Also a used-up limit, after agy's own nine tries: a rate limit would hold back every
        // agent, Claude's too.
        ErrorKind::Other
    };
    AgentEvent::Error {
        kind,
        message: format!("Gemini: {said}"),
        retryable: kind == ErrorKind::Api,
    }
}
