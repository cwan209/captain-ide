//! What the person has read when they write "都合了吧": the PRs in it are the ones they mean.

use captain_core::{CaptainMessage, CaptainMessageKind, Origin};

use super::pr::spoken;

/// What the person has read or written before the row `end`.
pub(super) fn told(items: &[CaptainMessage], end: usize) -> Vec<&str> {
    let before = items.iter().take(end).enumerate();
    let texts = before.filter(|(i, m)| match m.kind {
        CaptainMessageKind::UserText => matches!(m.origin, Origin::User | Origin::CaptainSay),
        CaptainMessageKind::AssistantText => {
            matches!(m.origin, Origin::User | Origin::CaptainSay) || answers_them(items, *i)
        }
        _ => false,
    });
    texts.map(|(_, m)| m.body.as_str()).collect()
}

/// Whether the text at `at` belongs to the turn of a notice into which the person wrote: that turn
/// answers them too. "还开着哪些？" got its list of four PRs so, and "都合了吧" merged one of them (real
/// Claude, 12/26). News nobody asked for is not what they answer.
fn answers_them(items: &[CaptainMessage], at: usize) -> bool {
    let Some(turn) = items.get(at).map(|m| m.turn_id.as_str()) else {
        return false;
    };
    let mut since = items.iter().take(at).skip_while(|m| m.turn_id != turn);
    since.any(|m| spoken(m, items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use CaptainMessageKind::{AssistantText, UserText};

    fn row(turn: &str, origin: Origin, kind: CaptainMessageKind, body: &str) -> CaptainMessage {
        CaptainMessage {
            id: format!("m_{body}"),
            run_id: "r_1".into(),
            turn_id: turn.into(),
            origin,
            kind,
            body: body.into(),
            ok: None,
            created_at: "2026-12-26T15:38:57.724Z".into(),
        }
    }

    #[test]
    fn the_answer_in_the_turn_of_a_notice_was_read() {
        let asked = [
            row("1", Origin::Agent, UserText, "task done"),
            row("2", Origin::User, UserText, "which are open?"),
            row("1", Origin::Agent, AssistantText, "these four"),
            row("3", Origin::User, UserText, "merge them all"),
        ];
        assert_eq!(told(&asked, 3), ["which are open?", "these four"]);
        // Written before the notice came: its turn says nothing to them.
        let news = [
            row("2", Origin::User, UserText, "thanks"),
            row("1", Origin::Agent, UserText, "task done"),
            row("1", Origin::Agent, AssistantText, "a new one is open"),
        ];
        assert_eq!(told(&news, 3), ["thanks"]);
    }
}
