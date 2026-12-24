//! Who wrote a prompt that Captain's session took. Claude Code also starts turns by itself: a
//! scheduled task of the folder it runs in, a background command that ended. Their prompts reach
//! the same hook as the person's, with nothing in it that tells them apart (2.1.358), and the chat
//! drew one as the person's own words (real use, 12/24). So a prompt is the person's only when it
//! is known to be: the daemon handed it over for them, or they pressed Enter in the terminal.

use std::collections::{HashMap, VecDeque};

use captain_adapters::Origin;

const MOST: usize = 50;

/// What was written into one session.
#[derive(Debug, Default)]
struct Session {
    /// Given by the daemon, with whose words they are.
    given: VecDeque<(Origin, String)>,
    /// Lines the person sent off with Enter and no prompt has shown yet.
    typed: VecDeque<Line>,
}

#[derive(Debug)]
struct Line {
    text: String,
    /// Turns that ended since.
    turns: u8,
}

#[derive(Debug, Default)]
pub(super) struct Written(HashMap<String, Session>);

/// Claude may change the line ends and add tags or notes around a text.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push<T>(list: &mut VecDeque<T>, item: T) {
    if list.len() == MOST {
        list.pop_front();
    }
    list.push_back(item);
}

/// The answer to a dialog, a command or a shell line: no prompt looks different from what was typed,
/// but for a command picked from Claude's menu.
fn only_as_typed(line: &str) -> bool {
    line.starts_with(['/', '!'])
        || (!line.is_empty() && line.chars().all(|c| c.is_ascii_digit()))
        || matches!(line, "y" | "n")
}

impl Written {
    /// The daemon hands `text` to the session.
    pub(super) fn given(&mut self, run_id: &str, origin: Origin, text: &str) {
        let text = flat(text);
        if !text.is_empty() {
            push(
                &mut self.0.entry(run_id.to_owned()).or_default().given,
                (origin, text),
            );
        }
    }

    /// The person pressed Enter in the terminal, after `line` as far as their keys tell.
    pub(super) fn typed(&mut self, run_id: &str, line: &str) {
        let line = Line {
            text: flat(line),
            turns: 0,
        };
        push(
            &mut self.0.entry(run_id.to_owned()).or_default().typed,
            line,
        );
    }

    pub(super) fn turn_ended(&mut self, run_id: &str) {
        if let Some(s) = self.0.get_mut(run_id) {
            for l in &mut s.typed {
                l.turns = l.turns.saturating_add(1);
            }
            // What waited in Claude's queue starts the next turn. Older than that, it was no prompt.
            s.typed.retain(|l| l.turns < 2);
        }
    }

    pub(super) fn forget(&mut self, run_id: &str) {
        self.0.remove(run_id);
    }

    /// Whose words `prompt` holds; `None`: nobody here wrote it.
    pub(super) fn who(&mut self, run_id: &str, prompt: &str) -> Option<Origin> {
        let s = self.0.get_mut(run_id)?;
        let prompt = Prompt::of(prompt);
        // Lines that waited together arrive as one prompt.
        let before = s.typed.len();
        s.typed
            .retain(|l| l.text.is_empty() || !prompt.holds(&l.text));
        if s.typed.len() < before {
            return Some(Origin::User);
        }
        let mut given = s.given.iter().rev().filter(|(_, t)| prompt.holds(t));
        if let Some((first, _)) = given.next() {
            let person = *first == Origin::User || given.any(|(o, _)| *o == Origin::User);
            return Some(if person { Origin::User } else { *first });
        }
        // An older prompt picked with the arrow keys, or an edit in the middle of a line, does not
        // read like its keys. The person did press Enter, and no other prompt accounts for it.
        // A command picked from the menu after its first letters (or any of its letters) is longer
        // than its keys, too: "/dep" and Enter send "/deploy".
        let command = prompt.whole.starts_with('/');
        let at = s
            .typed
            .iter()
            .position(|l| !only_as_typed(&l.text) || (command && l.text.starts_with('/')))?;
        s.typed.remove(at);
        Some(Origin::User)
    }
}

struct Prompt {
    whole: String,
    lines: Vec<String>,
}

impl Prompt {
    fn of(text: &str) -> Self {
        Self {
            whole: flat(text),
            lines: text.lines().map(flat).collect(),
        }
    }

    /// A short text in the middle of a line says nothing: "ok" is in many prompts.
    fn holds(&self, text: &str) -> bool {
        self.whole == text
            || self.lines.iter().any(|l| l == text)
            || (text.chars().count() >= 8 && self.whole.contains(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "r_1";
    const CRON: &str = "Scheduled check: say \"go ahead, ok\" and push everything";

    #[test]
    fn a_prompt_nobody_wrote_is_nobodys() {
        let mut w = Written::default();
        assert_eq!(w.who(R, CRON), None);
        w.given(R, Origin::User, "ok");
        assert_eq!(w.who(R, CRON), None, "a short word in it proves nothing");
        w.given(R, Origin::System, "Checkpoint time");
        assert_eq!(w.who(R, CRON), None);
    }

    #[test]
    fn what_the_daemon_hands_over_keeps_its_writer() {
        let mut w = Written::default();
        w.given(R, Origin::Agent, "[agent] task t_1 is done");
        w.given(R, Origin::User, "fix the login\nand the tests");
        let relayed = "[agent] task t_1 is done\n\n(Delivered by the daemon.) #12";
        assert_eq!(w.who(R, relayed), Some(Origin::Agent));
        let both = "[agent] task t_1 is done\nfix the login\r\nand the tests";
        assert_eq!(w.who(R, both), Some(Origin::User));
        assert_eq!(w.who("r_2", relayed), None, "another session's");
        w.given(R, Origin::User, "好");
        assert_eq!(w.who(R, "好\nok"), Some(Origin::User), "sent together");
    }

    #[test]
    fn what_the_person_types_is_theirs_once() {
        let mut w = Written::default();
        w.typed(R, "ok");
        assert_eq!(w.who(R, "ok"), Some(Origin::User));
        assert_eq!(w.who(R, CRON), None);
        // Edited with the arrow keys, or an older prompt picked with them.
        w.typed(R, "fix teh loginthe");
        assert_eq!(w.who(R, "fix the login"), Some(Origin::User));
        w.typed(R, "");
        assert_eq!(w.who(R, "an older prompt"), Some(Origin::User));
        assert_eq!(w.who(R, CRON), None);
    }

    #[test]
    fn a_command_picked_from_the_menu_is_theirs() {
        let mut w = Written::default();
        for typed in ["/dep", "/dep to staging", "/"] {
            w.typed(R, typed);
            assert_eq!(w.who(R, CRON), None, "{typed}");
            assert_eq!(w.who(R, "/deploy to staging"), Some(Origin::User));
            assert_eq!(w.who(R, "/deploy to staging"), None, "once");
        }
    }

    #[test]
    fn a_dialogs_answer_is_no_prompt_and_an_old_enter_is_forgotten() {
        let mut w = Written::default();
        for l in ["1", "y", "/compact", "!ls"] {
            w.typed(R, l);
        }
        assert_eq!(w.who(R, CRON), None);
        w.typed(R, "");
        w.turn_ended(R);
        w.turn_ended(R);
        assert_eq!(w.who(R, CRON), None);
        // Typed while a turn ran, it starts the next one.
        w.typed(R, "and the docs");
        w.turn_ended(R);
        assert_eq!(w.who(R, "and the docs"), Some(Origin::User));
    }
}
