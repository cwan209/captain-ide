//! A workspace Claude has not trusted yet holds Captain at Claude's trust check (#393). The card
//! for it sat in Needs you while the Captain panel said "在忙" and its input went to a run that
//! never started, which on a first install reads as a hang after setting the workspace (Luke
//! 12/21). So the panel shows the card itself, and its input answers it or waits for Captain.

use serde_json::{Value, json};

use crate::store::model::{Ask, Data};
use crate::tf;
use crate::views::asks::wording::{TRUST_WS, person_text};

/// The open trust card, while Captain waits on it.
#[must_use]
pub fn trust_ask(d: &Data) -> Option<&Ask> {
    d.asks()
        .find(|a| a.state == "open" && a.route_to == "user" && a.body.starts_with(TRUST_WS))
}

/// What the panel says above the conversation while the card is open. The Needs-you wording
/// points at that card's 回答 (A); here the button and the input box are the ways to answer.
#[must_use]
pub fn trust_text(a: &Ask) -> String {
    let body = captain_protocol::renamed(&a.body);
    let Some(rest) = body.strip_prefix(TRUST_WS) else {
        return person_text(a).unwrap_or_else(|| a.body.clone());
    };
    let ws = rest.split(", so Quoll cannot start").next().unwrap_or(rest);
    tf!(
        "Claude 还没信任工作区 {ws}，Quoll 起不来。点下面的按钮信任这个文件夹，或者在输入框里写「信任」回车；也可以自己在那里开一次 claude，选 Yes, I trust this folder。你已经发的话会在 Quoll 起来后交给它。",
        "Claude has not been trusted in the workspace {ws}, so Quoll cannot start. Press the button below to trust this folder, or type trust in the box and press Enter; or open claude there once and choose \"Yes, I trust this folder\". What you already sent goes to Quoll once it starts."
    )
}

/// The daemon's yes words (`says_trust` in `captain/service/trust_ask.rs`).
#[must_use]
pub fn says_trust(text: &str) -> bool {
    let a = text.trim().to_lowercase();
    ["trust", "y", "yes", "信任", "是", "好", "ok"] // lang: as-is
        .contains(&a.trim_end_matches(['.', '。', '!', '！']))
}

/// The answer the panel's button gives.
#[must_use]
pub fn answer(ask: &Ask) -> (&'static str, Value) {
    ("ask.answer", json!({"id": ask.id, "text": "trust"}))
}

/// Where the input box's words go. While the trust card is open, a yes answers it; anything else
/// goes through `captain.send`, which keeps it as the message Captain starts with once trusted
/// (`run.send` to the held run was lost).
#[must_use]
pub fn route(d: &Data, live_run: Option<String>, text: &str) -> (&'static str, Value) {
    if let Some(ask) = trust_ask(d) {
        if says_trust(text) {
            return answer(ask);
        }
        return ("captain.send", json!({"text": text}));
    }
    match live_run {
        Some(run) => ("run.send", json!({"id": run, "text": text})),
        None => ("captain.send", json!({"text": text})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_card() -> Data {
        Data {
            loose_asks: vec![Ask {
                id: "a_t".into(),
                body: format!(
                    "{TRUST_WS}/w/repos, so Quoll cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\"."
                ),
                state: "open".into(),
                route_to: "user".into(),
                kind: "stuck".into(),
                ..Ask::default()
            }],
            ..Data::default()
        }
    }

    #[test]
    fn the_open_card_is_found_and_worded_in_chinese() {
        let d = with_card();
        let a = trust_ask(&d).unwrap();
        let text = trust_text(a);
        assert!(
            text.contains("/w/repos") && text.contains("按钮") && !text.contains("（A）"),
            "{text}"
        );
        assert!(trust_ask(&Data::default()).is_none());
    }

    #[test]
    fn input_answers_the_card_or_waits_for_captain() {
        let d = with_card();
        let held = Some("r_held".to_owned());
        let (m, p) = route(&d, held.clone(), "信任");
        assert_eq!(
            (m, p["id"].as_str(), p["text"].as_str()),
            ("ask.answer", Some("a_t"), Some("trust"))
        );
        let (m, p) = route(&d, held.clone(), "帮我看看 README");
        assert_eq!(
            (m, p["text"].as_str()),
            ("captain.send", Some("帮我看看 README"))
        );
        let (m, _) = route(&Data::default(), held, "hi");
        assert_eq!(m, "run.send");
        let (m, _) = route(&Data::default(), None, "hi");
        assert_eq!(m, "captain.send");
    }
}
