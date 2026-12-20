//! A host the agent's Bash sandbox refused (desktop dogfood #603). Claude 2.1.353 no longer waits
//! on its network prompt: the command fails, the turn ends, and the prompt (`Allow <host> in the
//! sandbox? ctrl+x y always · ctrl+x o this session · ctrl+x d deny`) stays under it until someone
//! presses a key there. Its only other sign is a `Notification` hook ("A sandboxed command needs
//! network access") with no host in it, so the host is read off the screen (Mac mini probe 12/20).
//!
//! So the person gets a Needs-you card naming the host and the task. Allow presses ctrl+x o: the
//! host is allowed for that Claude session only (this run), and Claude retries by itself. A
//! `--settings` edit would not do: Claude does not reload it while running. Deny presses ctrl+x d
//! and tells the agent. The card closes when answered or when the run ends; the agent moving on
//! does not close it, since the prompt waits regardless.
//!
//! If the prompt is gone by the time the person allows (a newer one replaced it), the host is
//! remembered for the run and the agent is told to retry: the next refusal of that host is
//! allowed at once, with no second card.

use std::sync::LazyLock;

use captain_adapters::{Origin, SendAction};
use captain_core::{Ask, AskKind, Run};
use regex::Regex;

use super::{Runs, lock};
use crate::supervisor::DeliverResult;

const LEAD: &str = "沙箱拦下了网络访问";
const HOST: &str = "主机：";
/// How long a turn's end waits for Claude to draw its network prompt.
const PROMPT_POLLS: u32 = 10;
const PROMPT_POLL: std::time::Duration = std::time::Duration::from_millis(200);
/// When the screen names no host.
const UNKNOWN: &str = "?";

static PROMPT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"Allow (\S+) in the sandbox\?").ok());

/// The host of one of these cards: the daemon's own, about a run, in the shape [`body`] writes.
#[must_use]
pub fn host_of(ask: &Ask) -> Option<String> {
    if ask.kind != AskKind::Permission
        || ask.author != "system"
        || ask.run_id.is_none()
        || !ask.body.starts_with(LEAD)
    {
        return None;
    }
    let host = ask.body.lines().last()?.strip_prefix(HOST)?;
    Some(host.to_owned())
}

fn body(run: &Run, title: Option<&str>, host: &str) -> String {
    let shown = if host == UNKNOWN {
        "一个不在允许列表里的主机"
    } else {
        host
    };
    let task = title.map_or_else(String::new, |t| format!("（任务「{t}」）"));
    [
        format!(
            "{LEAD}：{}{task}想访问 {shown}，被拦下了。",
            run.role.as_str()
        ),
        format!("允许：只对这次运行放行 {shown}，它会自己重试。拒绝：告诉它不能访问。"),
        String::new(),
        format!("{HOST}{host}"),
    ]
    .join("\n")
}

/// `host` without a trailing `:port`.
fn bare(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((h, port)) if !h.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    }
}

/// The host of the newest network prompt in `screen`.
fn prompted(screen: &str) -> Option<String> {
    PROMPT
        .as_ref()?
        .captures_iter(screen)
        .last()
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned())
}

impl Runs {
    fn prompt_on_screen(&self, run_id: &str) -> Option<String> {
        self.sup.text(run_id, 80).and_then(|(t, _, _)| prompted(&t))
    }

    /// ctrl+x then `key` into the run's terminal, where the network prompt reads it.
    async fn press(&self, run_id: &str, key: char) -> bool {
        let action = SendAction::Pty {
            bytes: format!("\u{18}{key}"),
            require_input_prompt: false,
        };
        let shown = |_: &captain_adapters::ScreenProbe| true;
        self.sup.deliver(run_id, &action, &shown).await == DeliverResult::Delivered
    }

    /// The sandbox refused a host: allow it at once if the person already did for this run,
    /// else file one card for it.
    pub(super) async fn on_network_refused(&self, run: &Run, hint: Option<String>) {
        // The prompt's own host first: it is the one the keys answer. The hook's hint carries a
        // port ("example.com:443") the prompt leaves out.
        let host = self
            .prompt_on_screen(&run.id)
            .or_else(|| hint.map(|h| bare(&h).to_owned()))
            .unwrap_or_else(|| UNKNOWN.to_owned());
        let on_screen = self.prompt_on_screen(&run.id).is_some();
        let decided = lock(&self.st)
            .net_decided
            .get(&(run.id.clone(), host.clone()))
            .copied();
        match decided {
            // Already allowed for this run: answer the new prompt the same way, no second card.
            Some(true) if on_screen => {
                if !self.press(&run.id, 'o').await {
                    tracing::warn!(run_id = %run.id, host, "could not allow a host already allowed");
                }
                return;
            }
            // A late hook for a prompt the person already answered: a bare key would be typed
            // into Claude's input instead.
            Some(_) if !on_screen => return,
            _ => {}
        }
        let open = self
            .store
            .query(|c| c.ask_open_of_run(&run.id))
            .unwrap_or_default();
        if open
            .iter()
            .any(|a| host_of(a).is_some_and(|h| h == host || host == UNKNOWN))
        {
            return;
        }
        let title = run
            .task_id
            .as_deref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map(|t| t.task.task.title);
        tracing::info!(run_id = %run.id, host, "sandbox refused a host: asking the person");
        self.ask(
            &run.id,
            run.task_id.clone(),
            AskKind::Permission,
            body(run, title.as_deref(), &host),
            None,
        );
    }

    /// Right after a turn ends: whether Claude drew a network prompt under it (or one's card is
    /// open). Claude's own Notification comes ~6 s after an idle turn end, and never if a new turn
    /// starts first (the handover reminder did, #636), so the card goes out now.
    pub async fn sandbox_prompt_after_turn(&self, run_id: &str) -> bool {
        for _ in 0..PROMPT_POLLS {
            let Ok(run) = self.get(run_id) else {
                return false;
            };
            if run.state.is_terminal() {
                return false;
            }
            if self.prompt_on_screen(run_id).is_some() {
                self.on_network_refused(&run, None).await;
                return true;
            }
            let open = self
                .store
                .query(|c| c.ask_open_of_run(run_id))
                .unwrap_or_default();
            if open.iter().any(|a| host_of(a).is_some()) {
                return true;
            }
            tokio::time::sleep(PROMPT_POLL).await;
        }
        false
    }

    /// The person decided a network card.
    pub async fn on_network_decided(&self, ask: &Ask) {
        let (Some(host), Some(run_id)) = (host_of(ask), ask.run_id.as_deref()) else {
            return;
        };
        let Ok(run) = self.get(run_id) else { return };
        if run.state.is_terminal() {
            return;
        }
        let allow = ask.answer.as_deref() == Some("allow");
        let on_screen = self
            .prompt_on_screen(run_id)
            .is_some_and(|h| h == host || host == UNKNOWN);
        let pressed = on_screen && self.press(run_id, if allow { 'o' } else { 'd' }).await;
        if host != UNKNOWN {
            lock(&self.st)
                .net_decided
                .insert((run_id.to_owned(), host.clone()), allow);
        }
        let text = if allow {
            if pressed {
                // Claude retries the command by itself once the prompt is answered.
                return;
            }
            format!(
                "[Captain] The person allowed network access to {host} for this run. Run the command that needed it again."
            )
        } else {
            format!(
                "[Captain] The person did not allow network access to {host}. Do without it; if you cannot, ask with `capi ask create`."
            )
        };
        if let Err(e) = self.send_to_run(run_id, &text, Origin::System).await {
            tracing::warn!(run_id, error = %e, "could not tell the agent about its network card");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_prompt_names_the_host() {
        let screen = "⎿ Blocked a.com\n╭ Allow example.com in the sandbox?\n╰ ctrl+x y always · ctrl+x o this session · ctrl+x d deny";
        assert_eq!(prompted(screen).as_deref(), Some("example.com"));
        assert_eq!(prompted("nothing here"), None);
        assert_eq!(bare("example.com:443"), "example.com");
        assert_eq!(bare("example.com"), "example.com");
    }
}
