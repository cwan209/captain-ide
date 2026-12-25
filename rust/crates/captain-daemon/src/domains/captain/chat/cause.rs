//! Which message of the person's what Captain does now comes from. The chat marks a message only when
//! that is sure; the briefs also take the words that perhaps are meant (`service/made.rs`).

use std::collections::HashSet;

use captain_core::Origin;

use super::{Chat, Turn};

/// The person's message, or messages, that a task comes from or was changed for.
#[derive(Debug, PartialEq, Eq)]
pub struct Cause {
    /// Its turn. Several when Captain has read them together: it is for one of them, or for all.
    pub turn_ids: Vec<String>,
    /// It is for that one alone, not for another, nor for an agent's news it was read with.
    pub sure: bool,
    /// Messages the person sent after it, by turn and text. Only while Captain has read none of
    /// them is it certain that the task is not for one of those.
    pub later: Vec<(String, String)>,
}

impl Chat {
    /// Captain created a task: from which message of the person's. A subtask of a task made in the
    /// same turn is part of that one and has no cause of its own.
    pub fn made(&mut self, task_id: &str, parent: Option<&str>) -> Option<Cause> {
        let (turn, _) = self.active_key()?;
        if self.made.0 != turn {
            self.made = (turn, HashSet::new());
        }
        let part = parent.is_some_and(|p| self.made.1.contains(p));
        self.made.1.insert(task_id.to_owned());
        if part {
            return None;
        }
        self.cause()
    }

    /// Captain changed a task that stood already, or passed something on to its agent: from which
    /// message of the person's. Once a turn, and again when Captain has read one more since; not for
    /// a task made in it.
    pub fn changed(&mut self, task_id: &str) -> Option<Cause> {
        let (turn, _) = self.active_key()?;
        if self.made.0 == turn && self.made.1.contains(task_id) {
            return None;
        }
        if self.changed.0 != turn {
            self.changed = (turn, HashSet::new());
        }
        let cause = self.cause()?;
        let read = (task_id.to_owned(), cause.turn_ids.len());
        self.changed.1.insert(read).then_some(cause)
    }

    fn cause(&self) -> Option<Cause> {
        let person = |t: &&Turn| t.origin == Origin::User;
        let Some(c) = &self.current else {
            // A message that waited in Claude's queue starts its turn unannounced. With others
            // waiting, one of them may have gone into an earlier answer: which it is, is a guess.
            let waiting = self.pending.iter().filter(person);
            let turn_ids: Vec<String> = waiting.map(|t| t.id.clone()).collect();
            return (!turn_ids.is_empty()).then_some(Cause {
                turn_ids,
                sure: self.pending.len() == 1,
                later: Vec::new(),
            });
        };
        let own = Some(c).filter(person).map(|c| c.id.clone());
        let sure = own.is_some() && c.beside.is_empty();
        let turn_ids: Vec<String> = own.into_iter().chain(c.beside.iter().cloned()).collect();
        let after = self.pending.iter().position(|t| t.id == c.id);
        let later = self.pending.iter().skip(after.map_or(0, |i| i + 1));
        let later = later.filter(person);
        (!turn_ids.is_empty()).then(|| Cause {
            turn_ids,
            sure,
            later: later.map(|t| (t.id.clone(), t.wire.clone())).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use captain_adapters::AgentEvent;

    use super::*;

    fn input(t: &str, mid: bool) -> AgentEvent {
        AgentEvent::UserInput {
            text: t.into(),
            msg_id: None,
            mid_turn: mid,
            origin: None,
        }
    }

    fn ended(last: Option<&str>) -> AgentEvent {
        AgentEvent::TurnEnded {
            last_message: last.map(str::to_owned),
            background_work: false,
        }
    }

    fn cause(turns: &[&String], sure: bool, later: &[(&String, &str)]) -> Cause {
        Cause {
            turn_ids: turns.iter().map(|t| (*t).clone()).collect(),
            sure,
            later: later
                .iter()
                .map(|(t, w)| ((*t).clone(), (*w).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn a_task_comes_from_one_message_only_when_there_is_no_doubt() {
        let mut c = Chat::default();
        assert_eq!(c.made("t_0", None), None);
        let (fix, wire, _) = c.input(Origin::User, "fix login", None);
        c.on_event(&input(&wire, false));
        assert_eq!(c.made("t_1", None), Some(cause(&[&fix], true, &[])));
        assert_eq!(c.made("t_2", Some("t_1")), None, "part of t_1");
        assert_eq!(
            c.made("t_3", Some("t_old")),
            Some(cause(&[&fix], true, &[]))
        );
        assert_eq!(c.changed("t_3"), None, "made in this turn");
        assert_eq!(c.changed("t_old"), Some(cause(&[&fix], true, &[])));
        assert_eq!(c.changed("t_old"), None, "once");
        // The next one waits: Captain may have read it already.
        let (next, wire, _) = c.input(Origin::User, "and the tests", None);
        let waits = [(&next, "and the tests")];
        assert_eq!(c.made("t_4", None), Some(cause(&[&fix], true, &waits)));
        c.on_event(&ended(Some("Started.")));
        assert_eq!(
            c.made("t_5", None),
            Some(cause(&[&next], true, &[])),
            "queued"
        );
        c.on_event(&input(&wire, false));
        assert_eq!(c.changed("t_old"), Some(cause(&[&next], true, &[])));
        // Read in the middle of the turn: the task is for either.
        let (docs, wire, _) = c.input(Origin::User, "docs too", None);
        c.on_event(&input(&wire, true));
        assert_eq!(
            c.made("t_6", None),
            Some(cause(&[&next, &docs], false, &[]))
        );
        assert_eq!(c.changed("t_old"), Some(cause(&[&next, &docs], false, &[])));
        c.on_event(&ended(None));
        // An agent's news is no message of the person's, but one can be read with it.
        let (_, wire, _) = c.input(Origin::Agent, "task t_1 is now done", None);
        c.on_event(&input(&wire, false));
        assert_eq!(c.made("t_7", None), None);
        assert_eq!(c.changed("t_1"), None);
        let (more, wire, _) = c.input(Origin::User, "no, until 18:00", None);
        c.on_event(&input(&wire, true));
        assert_eq!(c.changed("t_1"), Some(cause(&[&more], false, &[])));
    }
}
