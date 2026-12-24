//! The person's words when the agent's terminal is not at an empty prompt. Text they left unsent
//! in the input box is set aside for them; with anything else in the way (a dialog, a picker) the
//! words wait here, with a card that says so, and go by themselves once the prompt is back. They
//! never take the agent's inbox instead: Claude calls every message there another session's, and
//! Captain refused a "yes, start" that came that way (exploratory test 12/22).

use std::sync::Arc;
use std::time::Duration;

use captain_adapters::{Adapter, Origin, ScreenProbe, SendAction};
use captain_core::RunState;
use tokio::time::{Instant, sleep};

use super::{NOT_DELIVERED, NeedsUser, Queued, Runs, lock};
use crate::supervisor::DeliverResult;

const POLL: Duration = Duration::from_millis(250);
/// The agent brings the text back within a tenth of a second when it does so by itself.
const BACK_BY_ITSELF: Duration = Duration::from_millis(1000);
/// A picker someone is just using closes by then: no card for that.
const CARD_AFTER: Duration = Duration::from_secs(3);

impl Runs {
    /// True when the box held unsent text and the keys that set it aside were pressed.
    pub(super) async fn set_draft_aside(&self, run_id: &str, adapter: &Arc<dyn Adapter>) -> bool {
        let keys = |s: &ScreenProbe| adapter.draft_aside_keys(s);
        let Some(k) = self.sup.probe(run_id).as_ref().and_then(keys) else {
            return false;
        };
        let pressed = self
            .press_when(run_id, k, &|s: &ScreenProbe| keys(s).is_some())
            .await;
        if pressed {
            tracing::info!(run_id, "unsent text in the input box set aside");
        }
        pressed
    }

    /// Claude leaves a command or shell line set aside: put it back. Not before it had the time to
    /// do so itself, as the same keys would then set the text aside again.
    pub(super) async fn bring_draft_back(&self, run_id: &str, adapter: &Arc<dyn Adapter>) {
        let keys = |s: &ScreenProbe| adapter.draft_back_keys(s);
        let deadline = Instant::now() + BACK_BY_ITSELF;
        while Instant::now() < deadline {
            sleep(POLL).await;
            if self.sup.probe(run_id).as_ref().and_then(keys).is_none() {
                return;
            }
        }
        if let Some(k) = self.sup.probe(run_id).as_ref().and_then(keys) {
            self.press_when(run_id, k, &|s: &ScreenProbe| keys(s).is_some())
                .await;
        }
    }

    async fn press_when(
        &self,
        run_id: &str,
        keys: &str,
        when: &(dyn Fn(&ScreenProbe) -> bool + Sync),
    ) -> bool {
        let action = SendAction::Pty {
            bytes: keys.to_owned(),
            require_input_prompt: true,
        };
        self.sup.deliver(run_id, &action, when).await == DeliverResult::Delivered
    }

    /// Whether something the person sent before `m` still waits for the prompt. Typed all the same,
    /// `m` would overtake it: the prompt may be back by now.
    pub(super) fn earlier_waits(&self, run_id: &str, m: &Queued) -> bool {
        let st = lock(&self.st);
        let mut waiting = st.queued.get(run_id).into_iter().flatten();
        waiting.any(|q| q.origin == Origin::User && q.msg_id < m.msg_id)
    }

    /// `aside_failed`: the box did not empty when its text was set aside, so that is not tried
    /// again; the words then wait for the prompt.
    pub(super) fn hold(&self, run_id: &str, m: Queued, aside_failed: bool) {
        let watched = {
            let mut st = lock(&self.st);
            put_back(st.queued.entry(run_id.to_owned()).or_default(), m);
            self.save_unread(&st, run_id);
            !st.holding.insert(run_id.to_owned())
        };
        tracing::info!(run_id, "the person's message waits for the prompt");
        if let (false, Some(me)) = (watched, self.me()) {
            let id = run_id.to_owned();
            tokio::spawn(async move { me.until_prompt(&id, aside_failed).await });
        }
    }

    async fn until_prompt(&self, run_id: &str, aside_failed: bool) {
        let started = Instant::now();
        let mut card = None;
        let free = loop {
            sleep(POLL).await;
            // The run's end takes `queued`; a message taken back leaves it empty.
            let waiting = lock(&self.st).queued.get(run_id).and_then(|q| {
                q.iter()
                    .find(|m| m.origin == Origin::User)
                    .map(|m| m.text.clone())
            });
            let (Some(text), Ok(run)) = (waiting, self.get(run_id)) else {
                break false;
            };
            if !run.state.is_live() {
                break false;
            }
            let Ok(adapter) = self.adapter(&run.adapter) else {
                break false;
            };
            if self.sup.probe(run_id).is_some_and(|s| {
                adapter.is_at_input_prompt(&s)
                    || (!aside_failed && adapter.draft_aside_keys(&s).is_some())
            }) {
                break true;
            }
            // A permission question has its own card, and its answer frees the prompt.
            if card.is_none()
                && started.elapsed() >= CARD_AFTER
                && run.state != RunState::WaitingPermission
            {
                let short: String = text.chars().take(200).collect();
                let body = format!(
                    "{NOT_DELIVERED} yet (the agent's terminal has a question, a menu or unsent text open; the message goes by itself once that is closed): {short}"
                );
                self.needs_user(&run, NeedsUser::MessageNotDelivered, body.clone(), None);
                card = Some(body);
            }
        };
        lock(&self.st).holding.remove(run_id);
        if free {
            self.flush_queued(run_id).await;
        }
        if let Some(body) = card {
            self.close_waiting_card(run_id, &body);
        }
    }

    fn close_waiting_card(&self, run_id: &str, body: &str) {
        let open = self
            .store
            .query(|c| c.ask_open_of_run(run_id))
            .unwrap_or_default();
        for a in open.iter().filter(|a| a.text() == body) {
            self.dismiss(&a.id, "the message no longer waits");
        }
    }
}

/// Before what the person sent after it: message ids are in order of time.
fn put_back(queue: &mut Vec<Queued>, m: Queued) {
    let later = |q: &Queued| q.origin == Origin::User && q.msg_id > m.msg_id;
    let at = queue.iter().position(later).unwrap_or(queue.len());
    queue.insert(at, m);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::runs::service::uuid_v4;

    #[test]
    fn words_that_found_no_prompt_stay_before_later_ones() {
        let sent: Vec<Queued> = ["one", "two", "three"]
            .map(|text| {
                std::thread::sleep(Duration::from_millis(2));
                Queued {
                    text: text.to_owned(),
                    msg_id: uuid_v4(),
                    origin: Origin::User,
                }
            })
            .to_vec();
        let mut queue = vec![sent[2].clone()];
        put_back(&mut queue, sent[0].clone());
        put_back(&mut queue, sent[1].clone());
        let texts: Vec<&str> = queue.iter().map(|q| q.text.as_str()).collect();
        assert_eq!(texts, ["one", "two", "three"]);
    }
}
