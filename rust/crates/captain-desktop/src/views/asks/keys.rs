//! One-key answers on the Needs-you cards, platform-free: `]` moves to the next card, a button's
//! letter runs it on the current card. A letter that does more than open a page only arms on the
//! first press, so a key meant for another pane can't let an agent through (Luke 12/19).

use super::card::Card;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    /// Make this card current.
    Next(String),
    /// First press of a `twice` key: say "press again".
    Arm { ask_id: String, key: char },
    /// Run button `button` of card `card` (indexes into the slice given).
    Run { card: usize, button: usize },
    /// Not a key of the cards. Whoever keeps the armed key drops it: in "say yes", the letters
    /// between two of the same key are typing, not a second press.
    Ignore,
}

/// What `key` (GPUI's key name, e.g. "y", "]") does with `cards` shown, `current` the selected
/// card (the first when none) and `armed` the key pressed once before.
#[must_use]
pub fn press(
    cards: &[Card],
    current: Option<&str>,
    armed: Option<&(String, char)>,
    key: &str,
) -> Press {
    let at = current
        .and_then(|c| cards.iter().position(|x| x.ask_id == c))
        .unwrap_or(0);
    let Some(card) = cards.get(at) else {
        return Press::Ignore;
    };
    if key == "]" {
        let next = cards.get((at + 1) % cards.len()).unwrap_or(card);
        return Press::Next(next.ask_id.clone());
    }
    let mut chars = key.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return Press::Ignore;
    };
    let Some(button) = card.buttons.iter().position(|b| b.key == ch) else {
        return Press::Ignore;
    };
    let again = armed.is_some_and(|(id, k)| *id == card.ask_id && *k == ch);
    if card.buttons[button].twice() && !again {
        return Press::Arm {
            ask_id: card.ask_id.clone(),
            key: ch,
        };
    }
    Press::Run { card: at, button }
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
            body: vec![],
            checks: vec![],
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
        assert_eq!(press(&cards, None, None, "]"), Press::Next("b".into()));
        assert_eq!(press(&cards, Some("b"), None, "]"), Press::Next("a".into()));
        assert_eq!(press(&[], None, None, "]"), Press::Ignore);
    }

    #[test]
    fn allow_needs_two_presses_on_the_same_card() {
        let cards = [card("a"), card("b")];
        let armed = ("a".to_owned(), 'y');
        assert_eq!(
            press(&cards, None, None, "y"),
            Press::Arm {
                ask_id: "a".into(),
                key: 'y'
            }
        );
        assert_eq!(
            press(&cards, None, Some(&armed), "y"),
            Press::Run { card: 0, button: 0 }
        );
        // Armed on another card does not count.
        assert!(matches!(
            press(&cards, Some("b"), Some(&armed), "y"),
            Press::Arm { .. }
        ));
        assert_eq!(
            press(&cards, Some("b"), None, "n"),
            Press::Run { card: 1, button: 1 }
        );
        assert_eq!(press(&cards, None, None, "q"), Press::Ignore);
        assert_eq!(press(&cards, None, None, "enter"), Press::Ignore);
    }
}
