//! One-key answers on the Needs-you cards, platform-free: a number presses that button of the open
//! card, `]` opens the next one. One press is enough, because an answer can be taken back for a
//! moment (`held`); letters do nothing, so a sentence meant for another box answers no card.

use super::card::Card;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    /// Open this card.
    Next(String),
    /// Run button `button` of card `card` (indexes into the slice given).
    Run { card: usize, button: usize },
    /// Not a key of the cards.
    Ignore,
}

/// What `key` (GPUI's key name, e.g. "1", "]") does with `cards` shown and card `open` open.
#[must_use]
pub fn press(cards: &[Card], open: Option<usize>, key: &str) -> Press {
    if key == "]" {
        let next = open.map_or(0, |at| (at + 1) % cards.len().max(1));
        return cards
            .get(next)
            .map_or(Press::Ignore, |c| Press::Next(c.ask_id.clone()));
    }
    let number = match key.as_bytes() {
        [n @ b'1'..=b'9'] => usize::from(n - b'1'),
        _ => return Press::Ignore,
    };
    match open.and_then(|at| Some((at, cards.get(at)?))) {
        Some((card, c)) if number < c.buttons.len() => Press::Run {
            card,
            button: number,
        },
        _ => Press::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::asks::card::{Act, Button, Kind, TextKind};

    fn card(id: &str) -> Card {
        let b = |key, act| Button {
            key,
            label: "x".into(),
            act,
        };
        Card {
            ask_id: id.into(),
            task_id: None,
            kind: Kind::Permission,
            label: "",
            title: String::new(),
            path: vec![],
            version: None,
            body: vec![],
            checks: vec![],
            command: String::new(),
            outside: false,
            details: String::new(),
            buttons: vec![
                b('y', Act::Text(TextKind::Answer)),
                b('n', Act::OpenTask("t".into())),
            ],
        }
    }

    #[test]
    fn bracket_cycles_through_the_cards() {
        let cards = [card("a"), card("b")];
        assert_eq!(press(&cards, Some(0), "]"), Press::Next("b".into()));
        assert_eq!(press(&cards, Some(1), "]"), Press::Next("a".into()));
        assert_eq!(press(&cards, None, "]"), Press::Next("a".into()));
        assert_eq!(press(&[], None, "]"), Press::Ignore);
    }

    #[test]
    fn a_number_presses_that_button_of_the_open_card() {
        let cards = [card("a"), card("b")];
        let run = |card, button| Press::Run { card, button };
        assert_eq!(press(&cards, Some(0), "1"), run(0, 0));
        assert_eq!(press(&cards, Some(1), "2"), run(1, 1));
        for key in ["3", "0", "y", "n", "enter", "12"] {
            assert_eq!(press(&cards, Some(0), key), Press::Ignore, "{key}");
        }
        // Every card is shut: a number has nothing in sight to answer.
        assert_eq!(press(&cards, None, "1"), Press::Ignore);
    }
}
