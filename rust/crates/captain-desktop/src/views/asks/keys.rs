//! One-key answers on the Needs-you cards, platform-free: a number presses that button of the open
//! card, `]` opens the next one. One press answers and cannot be taken back (Luke 12/23), so letters do
//! nothing and neither does a number typed after them: a sentence meant for another box answers no
//! card.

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

/// `key` is part of a text: a letter, a space or a sign, but none of the cards' own keys.
#[must_use]
pub fn is_text(key: &str) -> bool {
    key == "space" || (key.chars().count() == 1 && !"]123456789".contains(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::asks::card::{Act, Button, Kind, TextKind};

    fn card(id: &str) -> Card {
        let b = |act| Button {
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
            asked: None,
            body: vec![],
            checks: vec![],
            command: String::new(),
            outside: false,
            details: String::new(),
            buttons: vec![b(Act::Text(TextKind::Answer)), b(Act::OpenTask("t".into()))],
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
    fn letters_and_signs_are_text_and_the_cards_keys_are_not() {
        for key in ["a", "0", "space", "，", "-", "["] {
            assert!(is_text(key), "{key}");
        }
        for key in ["1", "9", "]", "enter", "up", "escape"] {
            assert!(!is_text(key), "{key}");
        }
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
