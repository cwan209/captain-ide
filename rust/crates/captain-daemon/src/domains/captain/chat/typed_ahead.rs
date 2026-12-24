//! Messages the person typed while Captain worked. Claude announces them at once and takes them in
//! at its next step; one typed after the last step, as the answer is being written, becomes a turn
//! of its own that nothing announces. Taken as part of the running turn, its answer went under the
//! message after it, whose own prompt then stood in the chat a second time (exploratory I108,
//! 12/24).

use super::{Chat, Turn};

#[derive(Debug, Default)]
pub(super) struct TypedAhead {
    /// Announced during the running turn, and no step has ended since.
    joined: Vec<Turn>,
    /// Those of the turn that ended: Claude goes on with them by itself.
    next: Vec<Turn>,
    /// The running turn is one of them.
    unannounced: bool,
}

impl Chat {
    pub(super) fn typed_ahead(&mut self, turn: Turn) {
        self.ahead.joined.push(turn);
    }

    /// Claude goes on to its next step, with all it was given so far.
    pub(super) fn step_ended(&mut self) {
        self.ahead.joined.clear();
        self.ahead.next.clear();
    }

    /// What was announced and may still wait for its turn.
    #[must_use]
    pub fn may_wait(&self) -> Vec<String> {
        self.ahead().map(|t| t.wire.clone()).collect()
    }

    /// These were read before the end of the running turn, whose answer is theirs too.
    pub fn were_read(&mut self, wires: &[String]) {
        // Nothing has shown the turn that is ending yet: it is the first one's.
        let first = self.current.is_none().then(|| self.ahead.next.first());
        let first = first.flatten().map(|t| t.id.clone());
        let waits = |t: &Turn| Some(&t.id) == first.as_ref() || !wires.contains(&t.wire);
        self.ahead.joined.retain(waits);
        self.ahead.next.retain(waits);
    }

    /// Captain says or does something: with no turn announced, the next message typed ahead has
    /// begun its own.
    pub(super) fn go_on_unannounced(&mut self) {
        if self.current.is_none() && !self.ahead.next.is_empty() {
            self.current = Some(self.ahead.next.remove(0));
            self.ahead.unannounced = true;
        }
    }

    /// Whether a prompt that seems to start a turn came during one nothing announced. If not, what
    /// was typed ahead is behind us.
    pub(super) fn during_unannounced(&mut self) -> bool {
        let during = self.ahead.unannounced && self.current.is_some();
        if !during {
            self.ahead = TypedAhead::default();
        }
        during
    }

    pub(super) fn turn_over(&mut self) {
        let joined = std::mem::take(&mut self.ahead.joined);
        self.ahead.next.extend(joined);
        self.ahead.unannounced = false;
    }

    /// Messages of the person's that Claude may still take up by itself.
    #[must_use]
    pub fn next_by_itself(&self) -> usize {
        self.ahead.next.len()
    }

    pub(super) fn ahead(&self) -> impl Iterator<Item = &Turn> {
        self.ahead.next.iter().chain(&self.ahead.joined)
    }

    pub(super) fn take_back_ahead(&mut self, wire: &str) -> Option<String> {
        let a = &mut self.ahead;
        [&mut a.joined, &mut a.next].into_iter().find_map(|v| {
            let i = v.iter().rposition(|t| t.wire == wire)?;
            Some(v.remove(i).id)
        })
    }
}

#[cfg(test)]
mod tests {
    use captain_adapters::AgentEvent;
    use captain_core::Origin;

    use super::*;

    fn prompt(wire: &str, mid_turn: bool) -> AgentEvent {
        AgentEvent::UserInput {
            text: wire.into(),
            msg_id: None,
            mid_turn,
            origin: Some(captain_adapters::Origin::User),
        }
    }

    fn ended(last: &str) -> AgentEvent {
        AgentEvent::TurnEnded {
            last_message: Some(last.into()),
            background_work: false,
        }
    }

    fn step() -> AgentEvent {
        AgentEvent::ToolCall {
            name: "Bash".into(),
            answers: None,
            summary: "ls".into(),
            ok: Some(true),
            refs: None,
            opened_pr: None,
        }
    }

    fn sent(c: &mut Chat, text: &str) -> String {
        c.input(Origin::User, text, None).0
    }

    #[test]
    fn a_message_typed_while_the_answer_is_written_gets_its_own_answer() {
        let mut c = Chat::default();
        let one = sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        let two = sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        assert_eq!(c.on_event(&ended("1"))[0].turn_id, one);
        assert_eq!(c.next_by_itself(), 1);
        // The third is sent as Captain works on the second, whose turn nothing announced.
        assert_eq!(c.on_event(&step())[0].turn_id, two);
        let three = sent(&mut c, "three");
        assert!(c.on_event(&prompt("three", false)).is_empty());
        assert_eq!(c.on_event(&ended("2"))[0].turn_id, two);
        assert_eq!(c.on_event(&ended("3"))[0].turn_id, three);
        assert_eq!((c.next_by_itself(), c.pending_turns()), (0, 0));
    }

    #[test]
    fn a_third_message_written_before_the_second_is_answered_stands_once() {
        let mut c = Chat::default();
        sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        let two = sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        c.on_event(&ended("1"));
        let three = sent(&mut c, "three");
        assert_eq!(c.on_event(&ended("2"))[0].turn_id, two);
        assert!(c.on_event(&prompt("three", false)).is_empty());
        assert_eq!(c.on_event(&ended("3"))[0].turn_id, three);
    }

    #[test]
    fn a_third_message_typed_as_the_second_is_answered_waits_for_its_own() {
        let mut c = Chat::default();
        sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        let two = sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        c.on_event(&ended("1"));
        let three = sent(&mut c, "three");
        assert!(c.on_event(&prompt("three", true)).is_empty());
        assert_eq!(c.on_event(&ended("2"))[0].turn_id, two);
        assert_eq!(c.on_event(&ended("3"))[0].turn_id, three);
    }

    #[test]
    fn a_message_taken_in_at_a_step_waits_for_no_answer_of_its_own() {
        let mut c = Chat::default();
        let one = sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        c.on_event(&step());
        assert_eq!(c.on_event(&ended("1 and 2"))[0].turn_id, one);
        assert_eq!(c.next_by_itself(), 0);
        let three = sent(&mut c, "three");
        c.on_event(&prompt("three", false));
        assert_eq!(c.on_event(&ended("3"))[0].turn_id, three);
    }

    #[test]
    fn a_message_taken_in_at_a_refused_step_waits_for_no_answer_either() {
        let mut c = Chat::default();
        let one = sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        c.were_read(&c.may_wait());
        assert_eq!(c.on_event(&ended("1 and 2"))[0].turn_id, one);
        assert_eq!(c.next_by_itself(), 0);
    }

    #[test]
    fn two_messages_that_waited_share_one_turn() {
        let mut c = Chat::default();
        sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        let two = sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        sent(&mut c, "three");
        c.on_event(&prompt("three", true));
        c.on_event(&ended("1"));
        c.were_read(&c.may_wait());
        assert_eq!(c.on_event(&ended("2 and 3"))[0].turn_id, two);
        assert_eq!(c.next_by_itself(), 0);
    }

    #[test]
    fn a_second_report_of_one_answer_starts_no_turn() {
        let mut c = Chat::default();
        sent(&mut c, "one");
        c.on_event(&prompt("one", false));
        sent(&mut c, "two");
        c.on_event(&prompt("two", true));
        c.on_event(&ended("1"));
        assert!(c.on_event(&ended("1")).is_empty());
        assert_eq!(c.next_by_itself(), 1);
        assert!(c.take_back("two").is_some());
        assert_eq!(c.next_by_itself(), 0);
    }
}
