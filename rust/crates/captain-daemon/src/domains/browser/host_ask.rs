//! A host the browser refused an agent (TECH_DESIGN §20.4: "or approve it once in Needs you"). The
//! refusal files one ask for the person per tree and host while it is open; their "yes" adds the
//! host as `browser.allow` does, and the agent hears the outcome.
//!
//! The ask itself carries what to allow: its task is the tree's root and its body names the host.
//! Only asks Captain wrote (author `system`) count, so an agent can't word an ask of its own that
//! widens the list when the person says yes; and nothing is lost when the daemon restarts.

use std::sync::{Arc, PoisonError};

use captain_adapters::Origin;
use captain_core::domains::asks::AskListParams;
use captain_core::{Ask, AskKind, AskState, CreateAskParams};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{AllowParams, Browser, guards, is_agent};
use crate::caller::Caller;
use crate::domain::{Call, CallOptions};
use crate::domains::trials::start::is_yes;
use crate::events::Committed;

const AUTHOR: &str = "system";
const PREFIX: &str = "Allow agents to use the shared browser on ";
const AFTER_HOST: &str = " for this task tree?";

/// The card's buttons. Without them the person had to know to type "yes".
const OPTIONS: [&str; 2] = ["Allow", "Don't allow"];

/// The hint on a refusal that `browser.allow` would lift. It names the ask, so an agent that cannot
/// go on without the page waits for the answer instead of trying again.
fn hint(ask: Option<&str>) -> String {
    let wait = ask.map_or_else(String::new, |id| {
        format!(" If you cannot go on without it, wait with `capi wait --any {id}:answered,dismissed --timeout 90s`.")
    });
    format!(
        "the person was asked in Needs you to allow this host; they can also run `capi browser allow <task> <host>`.{wait}"
    )
}

fn body(root: &str, host: &str) -> String {
    format!(
        "{PREFIX}{host}{AFTER_HOST} An agent was refused it: agents may act only on localhost and the \
         tree's allowed hosts. Allow lets every agent of this tree open, click and type there, \
         signed in as whoever is signed in to that window (same as `capi browser allow {root} \
         {host}`)."
    )
}

/// The host an allow-host ask names, if `a` is one.
fn host_of(a: &Ask) -> Option<&str> {
    if a.author != AUTHOR || a.kind != AskKind::Question {
        return None;
    }
    let (host, _) = a.body.strip_prefix(PREFIX)?.split_once(AFTER_HOST)?;
    (!host.is_empty() && !host.contains(char::is_whitespace)).then_some(host)
}

/// The host part of a refused URL, as `browser.allow` stores it.
pub(super) fn refused_host(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    u.host_str()
        .map(guards::normalize_host)
        .filter(|h| !h.is_empty())
}

/// Bus listener, under the store lock: only reads the batch.
pub(super) fn answered_by_user(b: &Committed) -> Vec<String> {
    b.0.iter()
        .filter(|e| e.json.get("type").and_then(Value::as_str) == Some("ask.answered"))
        .filter(|e| e.json.get("actor").and_then(Value::as_str) == Some("user"))
        .map(|e| e.entity_id.clone())
        .collect()
}

impl Browser {
    /// After refusing `host` to an agent: one open ask for the person per tree and host. Returns
    /// the refusal's hint.
    pub(super) fn ask_to_allow(&self, call: &Call, root: &str, host: Option<String>) -> String {
        hint(self.host_ask(call, root, host).as_deref())
    }

    /// The open ask for `host`, filed if there is none.
    fn host_ask(&self, call: &Call, root: &str, host: Option<String>) -> Option<String> {
        let host = host?;
        if !is_agent(call) || call.opts.dry_run {
            return None;
        }
        // Two refusals at once must not both find no ask and file two.
        let _one = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        let list = AskListParams {
            state: Some(AskState::Open),
            route_to: Some("user".into()),
            task_id: Some(root.to_owned()),
            cursor: None,
            limit: Some(500),
        };
        match self.store.query(|c| c.ask_list(&list)) {
            Ok(page) => {
                let same = |a: &Ask| host_of(a) == Some(host.as_str());
                if let Some(a) = page.items.into_iter().find(same) {
                    return Some(a.id);
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not look for an open allow-host ask");
                return None;
            }
        }
        let p = CreateAskParams {
            options: OPTIONS.map(str::to_owned).to_vec(),
            body: body(root, &host),
            task_id: Some(root.to_owned()),
            run_id: call.caller.run.as_ref().map(|r| r.id.clone()),
            kind: Some(AskKind::Question),
            route_to: Some("user".into()),
            request_id: None,
        };
        match self
            .store
            .command_as(AUTHOR, |c, ctx| c.ask_create(ctx, &p))
        {
            Ok(r) => Some(r.ask.id),
            Err(e) => {
                tracing::warn!(error = %e, host, "could not ask the person to allow a host");
                None
            }
        }
    }

    /// The person answered an ask; if it is an allow-host ask, act on it.
    pub(super) async fn on_answered(self: &Arc<Self>, ask_id: &str) {
        let Ok(ask) = self.store.query(|c| c.ask_get(ask_id)).map(|r| r.ask) else {
            return;
        };
        let (Some(host), Some(root)) = (host_of(&ask), ask.task_id.as_deref()) else {
            return;
        };
        let answer = ask.answer.as_deref().unwrap_or_default();
        let note = if is_yes(answer) {
            let call = Call {
                caller: Caller::user(),
                opts: CallOptions::default(),
                cancel: CancellationToken::new(),
                rt: Arc::clone(&self.rt),
            };
            let p = AllowParams {
                task_id: root.to_owned(),
                host: host.to_owned(),
                remove: None,
            };
            match self.allow(p, &call).await {
                Ok(_) => format!(
                    "[captain] The person allowed {host} in this task tree's browser; you may retry."
                ),
                Err(e) => {
                    tracing::warn!(error = %e, host, "could not allow a host the person approved");
                    format!("[captain] The person allowed {host}, but it could not be added: {e}")
                }
            }
        } else {
            format!(
                "[captain] The person did not allow {host} in this task tree's browser ({answer})."
            )
        };
        if let Some(run) = ask.run_id.as_deref()
            && let Err(e) = self
                .rt
                .run_control()
                .send_to_run(run, &note, Origin::System)
                .await
        {
            tracing::debug!(error = %e, run, "could not tell the agent about its host");
        }
    }
}

#[cfg(test)]
mod tests;
