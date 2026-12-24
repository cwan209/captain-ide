//! A plan the person sent back: who gets the note, and with which comments.

use std::sync::{Arc, PoisonError};

use captain_adapters::Origin;
use captain_core::{AskKind, CommentListParams, CommentThreadState, Core};
use captain_protocol::CaptainError;

use super::{PLAN_REVIEW_SEND_BACK, PlanReviews, draft_roots, planner, reviews_of, was_sent_back};
use crate::domains::heard::agents_are_back;
use crate::domains::plans::ended_planner;
use crate::domains::text::utf16_prefix;
use crate::run_control::short_id;

impl PlanReviews {
    /// The tree's open comment threads, so a sent-back plan carries everything the user left on it.
    fn open_comments(core: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
        let open = core.comment_list(&CommentListParams {
            root_id: Some(root_id.to_owned()),
            state: Some(CommentThreadState::Open),
            ..CommentListParams::default()
        })?;
        if open.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = vec![
            String::new(),
            format!(
                "Open comments on the plan ({}; capi comment list --root-id {} --state open):",
                open.len(),
                short_id(root_id)
            ),
        ];
        for t in open.iter().take(10) {
            let first = t
                .comments
                .first()
                .map(|c| c.body.replace('\n', " "))
                .unwrap_or_default();
            let on = if t.field == captain_core::CommentField::Node {
                String::new()
            } else {
                format!(
                    " on {} \"{}\"",
                    t.field.as_str(),
                    utf16_prefix(&t.quote, 60)
                )
            };
            out.push(format!(
                "- {}{on}: {}",
                short_id(&t.id),
                utf16_prefix(&first, 200)
            ));
        }
        if open.len() > 10 {
            out.push(format!("- … {} more", open.len() - 10));
        }
        out.push("Answer and resolve each as you revise (capi comment reply / resolve).".into());
        Ok(out)
    }

    /// What the person wrote when they sent this tree's plan back, oldest first: a checker that did
    /// not know it reported the flat plan they had asked for (real Claude, 12/24).
    pub fn sent_back_with(&self, root_id: &str) -> Result<Vec<String>, CaptainError> {
        let mut reviews = self.store.query(|c| reviews_of(c, root_id))?;
        reviews.retain(was_sent_back);
        reviews.sort_by(|a, b| a.answered_at.cmp(&b.answered_at));
        Ok(reviews.into_iter().filter_map(|a| a.answer).collect())
    }

    /// How many times the person has sent this tree's plan back since the daemon started.
    pub fn sent_backs(&self, root_id: &str) -> u32 {
        self.sent_back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(root_id)
            .copied()
            .unwrap_or_default()
    }

    /// Bus listener, before anything is done about these answers.
    pub(super) fn keep_untold(&self, asks: &[String]) {
        self.untold
            .update(|m| m.extend(asks.iter().map(|id| (id.clone(), ()))));
    }

    pub(super) async fn forward_all(&self, asks: &[String]) {
        for id in asks {
            if let Err(err) = self.forward_sent_back(id).await {
                tracing::warn!(error = %err, "could not forward a sent-back plan");
            }
            // A stopping daemon may have been refused: the next one tells it.
            if !self.rt.shutdown.is_cancelled() {
                self.untold.forget(id);
            }
        }
    }

    /// Plans sent back whose planner the last daemon did not get to tell: the card was gone, and
    /// the person's note with it (exploratory test, 12/24).
    pub(super) fn forward_untold(self: &Arc<Self>) {
        let left: Vec<String> = self.untold.all().into_keys().collect();
        if left.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if agents_are_back(&me.rt, &me.store).await {
                me.forward_all(&left).await;
            }
        });
    }

    /// An answered review whose tree is still a draft was sent back: Captain gets the note.
    pub(super) async fn forward_sent_back(&self, ask_id: &str) -> Result<(), CaptainError> {
        let text = self.store.query(|c| {
            let Ok(got) = c.ask_get(ask_id) else {
                return Ok(None);
            };
            let ask = got.ask;
            let (AskKind::PlanReview, Some(task_id), Some(answer)) =
                (ask.kind, &ask.task_id, &ask.answer)
            else {
                return Ok(None);
            };
            let Some(root) = c.task_nodes()?.get(task_id).cloned() else {
                return Ok(None);
            };
            // The card decides, not who drafted what is there now: with its leader gone, a plan
            // without subtasks looks like the person's own, and the note reached nobody
            // (exploratory test 12/23).
            if !ask.text().contains(PLAN_REVIEW_SEND_BACK)
                || !draft_roots(c)?.contains_key(&root.task.id)
            {
                return Ok(None);
            }
            let mut text = vec![
                format!(
                    "[plan sent back] The user did not approve the plan \"{}\" ({}). Their note:",
                    root.task.title,
                    short_id(&root.task.id)
                ),
                answer.clone(),
            ];
            text.extend(Self::open_comments(c, &root.task.id)?);
            text.push(String::new());
            text.push(format!(
                "Revise the draft tree (capi task set / task new / task move / task block); it stays a draft. \
                 When it is ready, run `capi plan submit {} --note \"<what you changed>\"` \
                 to put it back in their Needs you. Do not approve it yourself.",
                short_id(&root.task.id)
            ));
            let live = planner(c, &root.task.id)?;
            // With its run over, the leader is resumed, as for a comment: Quoll did not write this
            // plan, and nobody changed it (exploratory test 12/24).
            let ended = match live {
                Some(_) => None,
                None => ended_planner(c, &root.task.id)?,
            };
            Ok(Some((root.task.id, live, ended, text.join("\n"), answer.clone())))
        })?;
        let Some((root_id, live, ended, text, words)) = text else {
            return Ok(());
        };
        *self
            .sent_back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(root_id.clone())
            .or_default() += 1;
        self.forget_gaps(&root_id);
        let to = live.as_ref().or(ended.as_ref());
        self.comments.discard_for(&root_id, to.map(String::as_str));
        let rc = self.rt.run_control();
        let mut sent = match (&live, &ended) {
            (Some(run), _) => rc.send_to_run(run, &text, Origin::System).await.map(|_| ()),
            (None, Some(run)) => rc
                .write_to_agent(run, &text, &words, Origin::System)
                .await
                .map(|_| ()),
            (None, None) => rc.relay_to_captain(&text).await,
        };
        if let (Err(err), Some(run)) = (&sent, &ended) {
            tracing::warn!(run, error = %err, "could not resume the leader of a sent-back plan");
            sent = rc.relay_to_captain(&text).await;
        }
        if let Err(err) = sent {
            tracing::warn!(ask = ask_id, error = %err, "could not hand a sent-back plan to its planner");
        }
        Ok(())
    }
}
