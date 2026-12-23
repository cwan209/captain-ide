//! A source that cannot be read: how soon to try again, and the card about it (exploratory MR52,
//! 12/23). Two hours without network used to end with up to an hour more without news, because the
//! pause had grown with every try, and with a card that stayed after all was well again.

use captain_core::domains::asks::DismissParams;
use captain_core::{AskKind, AskListParams, AskState, Source, SourceState};
use captain_protocol::CaptainError;

use crate::domains::git::ship::is_offline;
use crate::store::Store;

/// Failures in a row before `backoff` becomes `error` (and one ask is raised).
const ERROR_AFTER: u32 = 3;
/// Without network the tries come at the usual pace, so more of them make up the same half hour.
const ERROR_AFTER_AWAY: u32 = 7;

/// GitHub was not reached. Asking again soon costs nobody anything, unlike after a refusal, and
/// after a rate limit it would make things worse.
pub(super) fn is_away(error: &str) -> bool {
    is_offline(error) && !error.to_lowercase().contains("rate limit")
}

/// The failures in a row, and those of them that make the next pause longer.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Failures {
    away: u32,
    pub slower: u32,
}

impl Failures {
    pub fn count(&mut self, error: &str) {
        if is_away(error) {
            self.away += 1;
            self.slower = 0;
        } else {
            self.slower += 1;
        }
    }

    pub fn state(self) -> SourceState {
        if self.slower >= ERROR_AFTER || self.away + self.slower >= ERROR_AFTER_AWAY {
            SourceState::Error
        } else {
            SourceState::Backoff
        }
    }
}

pub(super) fn actor(source: &Source) -> String {
    format!("source:{}", source.id)
}

/// `source`, as it was before, answers again: its card has nothing left to ask.
pub(super) fn close_card(store: &Store, source: &Source) {
    if source.state == SourceState::Error
        && let Err(e) = close(store, source)
    {
        tracing::warn!(source = source.name, error = %e, "could not close the card of a source that works again");
    }
}

fn close(store: &Store, source: &Source) -> Result<(), CaptainError> {
    let open = store.query(|c| {
        c.ask_all(&AskListParams {
            state: Some(AskState::Open),
            ..AskListParams::default()
        })
    })?;
    let by = actor(source);
    let start = super::defaults::broken_lead(&source.name);
    for a in open {
        // News about PRs are cards of the source too.
        if a.author == by && a.kind == AskKind::Event && a.body.starts_with(&start) {
            let p = DismissParams {
                id: a.id,
                reason: Some("it can be read again".into()),
            };
            store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refusal_makes_the_pause_longer() {
        let mut f = Failures::default();
        for _ in 0..6 {
            f.count("gh api graphql failed (1): error connecting to api.github.com");
            assert_eq!((f.slower, f.state()), (0, SourceState::Backoff));
        }
        f.count("gh api graphql failed (1): HTTP 502: Bad Gateway");
        assert_eq!((f.slower, f.state()), (0, SourceState::Error));

        let mut f = Failures::default();
        for n in 1..=3 {
            f.count("gh api graphql failed (1): API rate limit exceeded");
            assert_eq!(f.slower, n);
        }
        assert_eq!(f.state(), SourceState::Error);
    }
}
