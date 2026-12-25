use super::super::said;
use super::super::testkit::{ask, reads_well};
use super::*;
use crate::views::asks::daemon_text::Next;

#[test]
fn a_card_about_codex_names_codex_and_keeps_its_words() {
    let run = Some("r_01a2");
    let cards = [
        (
            "Codex cannot use the model \"gpt-9\" for \"Say hi\": there is no such model, or your account may not use it. Answer with a model's name: Quoll sets it on the task and starts it again.\nCodex says: not supported",
            "gpt-9",
            Next::Choose,
        ),
        (
            "Codex stopped with an error on \"Leave Claude\" and waits. Quoll has it go on by itself once Codex answers again. Send it a message to try right now.\nCodex says: high demand, try Claude",
            "high demand, try Claude",
            Next::OpenTask,
        ),
        (
            "Codex ended right after it started on \"Say hi\" (exit code 2), before it did anything.\nIts last words: error: Claude is no argument\nFix it (`capi doctor` checks Codex), then start the task again (`capi run start t_1`).",
            "error: Claude is no argument",
            Next::Start { leader: false },
        ),
    ];
    for (body, words, _) in &cards {
        let text = said(&ask("stuck", run, body)).unwrap().text;
        assert!(!text.replace(words, "").contains("Claude"), "{text}");
        assert!(!text.contains(HOLE), "{text}");
    }
    // The same card about Gemini says Gemini in the same places.
    let gemini = cards[2].0.replace("Codex", "Gemini");
    let said = said(&ask("stuck", run, &gemini)).unwrap();
    assert_eq!(said.label, "Gemini 打不开");
    assert!(said.text.contains("Claude is no argument") && !said.text.contains("Codex"));
    reads_well(
        cards
            .into_iter()
            .map(|(body, words, next)| (ask("stuck", run, body), words, next))
            .collect(),
    );
}
