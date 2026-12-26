//! How the other domains reach Captain.

use captain_core::Origin;
use captain_protocol::CaptainError;

use super::{Captain, core_origin};
use crate::run_control::SendOutcome;

impl crate::run_control::CaptainInbox for Captain {
    fn send<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        Box::pin(async move { Self::send(self, text).await.map(|(_, _, outcome)| outcome) })
    }

    fn relay<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(Self::relay(self, text))
    }

    fn notify<'a>(
        &'a self,
        origin: captain_adapters::Origin,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, ()> {
        Box::pin(async move {
            Self::notify(self, core_origin(origin), text).await;
        })
    }

    fn beside<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Option<String>> {
        Box::pin(self.beside_words(run_id, text))
    }

    fn mention(&self, text: &str) {
        Self::mention(self, Origin::System, text);
    }

    fn style_note(&self, run_id: &str, text: &str) {
        self.keep_style_note(run_id, text);
    }

    fn passed_on(&self, task_id: &str) {
        self.changed_for(task_id);
    }

    fn go_on<'a>(
        &'a self,
        run_id: &'a str,
        by: crate::run_control::StoppedBy,
    ) -> crate::domain::BoxFuture<'a, bool> {
        Box::pin(self.give_back(run_id, by))
    }
}
