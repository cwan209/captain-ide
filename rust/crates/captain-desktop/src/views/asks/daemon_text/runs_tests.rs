use super::super::said;
use super::super::testkit::{ask, daemon_writes, reads_well};
use super::*;

#[test]
fn a_folder_claude_does_not_trust_is_named_with_the_way_out() {
    let run = Some("r_01a2");
    reads_well(vec![
        (
            ask(
                "stuck",
                run,
                "Claude has not been trusted in /w/shop. Open `claude` there once and choose \"Yes, I trust this folder\", then start the run again.",
            ),
            "/w/shop",
            Next::Start { leader: false },
        ),
        (
            ask(
                "stuck",
                run,
                "Claude is showing its workspace trust dialog in /w/shop. Quoll does not answer it; take over the terminal and choose, or stop the run.",
            ),
            "/w/shop",
            Next::Terminal,
        ),
    ]);
}

#[test]
fn the_cards_read_well() {
    let run = Some("r_01a2");
    reads_well(vec![
        (
            ask(
                "question",
                run,
                "The leader of \"Shop\" (t_1) is waiting on you:\nWhich currency?",
            ),
            "Which currency?",
            Next::OpenTask,
        ),
        (
            ask(
                "question",
                run,
                "A message could not be delivered safely (the agent was not at an empty prompt): use tabs",
            ),
            "use tabs",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                run,
                "The agent is waiting for you in its terminal, to answer it. It says: \"Which one?\" Answer it in the run's terminal.",
            ),
            "Which one?",
            Next::Terminal,
        ),
        (
            ask(
                "permission",
                run,
                "The agent is waiting for you in its terminal, to allow something. Answer it in the run's terminal.",
            ),
            "",
            Next::Terminal,
        ),
        (
            ask(
                "event",
                None,
                "Source github-pr keeps failing to poll: gh: not signed in\nQuoll retries with backoff (at most hourly). After fixing it (for github-pr usually `gh auth status`), `capi source poll github-pr` checks now; `capi source set github-pr --no-enabled` silences it.",
            ),
            "gh: not signed in",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                run,
                "Run r_01a2 has shown no activity (no hook signal, no terminal output) for 20 min. Look at its terminal, send it a message, or stop it.",
            ),
            "20",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                run,
                "Run r_01a2 has not started its session after 2 min; its terminal may show a dialog. Take over the terminal to look, or stop it.",
            ),
            "2",
            Next::OpenTask,
        ),
        (
            ask(
                "interrupted",
                run,
                "Run r_01a2 could not resume its session, so r_01a3 started a fresh one from the task brief. Earlier conversation is not in its context.",
            ),
            "",
            Next::OpenTask,
        ),
        (
            ask(
                "interrupted",
                run,
                "Run r_01a2 could not resume its session, and a fresh start failed too: no such model. Start it again, or restart the daemon: it tries again then.",
            ),
            "",
            Next::Start { leader: false },
        ),
        (
            ask(
                "stuck",
                run,
                "Run r_01a2 stopped at Claude's trust dialog, and starting it again failed: no slot. Start it again. 2 message(s) sent to it were not delivered.",
            ),
            "no slot",
            Next::Start { leader: false },
        ),
    ]);
}

#[test]
fn a_turn_that_failed_reads_well() {
    let run = Some("r_01a2");
    reads_well(vec![
        (
            ask(
                "stuck",
                run,
                "Claude cannot use the model \"gpt-9\" for \"Say hi\": there is no such model, or your account may not use it. Answer with a model's name: Quoll sets it on the task and starts it again.\nClaude says: There's an issue with the selected model (gpt-9).",
            ),
            "gpt-9",
            Next::Choose,
        ),
        (
            ask(
                "stuck",
                run,
                "Claude cannot use the model \"gpt-9\" to verify \"Say hi\": there is no such model, or your account may not use it. Stop this run and verify the task again with another model.\nClaude says: x",
            ),
            "gpt-9",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                run,
                "Claude stopped with an error on \"Say hi\" and waits. Quoll has it go on by itself once Claude answers again. Send it a message to try right now.\nClaude says: API Error: 529 Overloaded",
            ),
            "529 Overloaded",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                run,
                "Claude stopped with an error on \"Say hi\" and waits. Once the cause is gone, send it a message and it goes on.\nClaude says: API Error: Rate limit reached",
            ),
            "API Error: Rate limit reached",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "The task could not start again on the model \"opus\": no slot. Start it by hand.",
            ),
            "no slot",
            Next::Start { leader: false },
        ),
    ]);
}

#[test]
fn a_question_of_claudes_before_it_starts_says_that_once_is_enough() {
    let body = format!(
        "{IN_TERMINAL}, to answer it. It says: \"New MCP server found in this project: db\" Answer it in the run's terminal. {ANSWER_ONCE}"
    );
    let s = said(&ask("stuck", Some("r_1"), &body)).unwrap();
    assert_eq!(s.next, Next::Terminal);
    assert!(
        s.text
            .contains("\nNew MCP server found in this project: db\n"),
        "{}",
        s.text
    );
    // Not only for this repository, and nothing that Claude keeps.
    let gemini = body.replace(ANSWER_ONCE, &format!("Gemini{ASKED_ONCE}"));
    let text = said(&ask("stuck", Some("r_1"), &gemini)).unwrap().text;
    assert!(
        !text.contains("Claude") && text.contains("\n只用回答一次"),
        "{text}"
    );
}

#[test]
fn several_agents_that_started_over_share_a_card() {
    let tasks = "- \"One\" (t_01a2)\n- \"Two (new)\" (t_01a3)";
    let s = said(&ask("interrupted", None, &format!("2{MANY_FRESH}{tasks}"))).unwrap();
    assert_eq!(s.next, Next::Read);
    assert!(
        s.text.ends_with("\n- \"One\"\n- \"Two (new)\""),
        "{}",
        s.text
    );
    assert!(!s.text.contains("task brief."), "{}", s.text);
}

#[test]
fn a_refused_model_offers_the_models_as_buttons() {
    use crate::views::asks::card::{Act, card};
    let mut a = ask(
        "stuck",
        Some("r_1"),
        "Claude cannot use the model \"gpt-9\" for \"Say hi\": x\nClaude says: y",
    );
    a.options = vec!["sonnet".into(), "opus".into()];
    let c = card(&crate::store::model::Data::default(), &a);
    let labels: Vec<&str> = c.buttons.iter().map(|b| b.label.as_str()).collect();
    assert_eq!(labels, ["sonnet", "opus", "自己写…", "不处理"]);
    let Act::Call(s) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0])
    };
    assert_eq!(s.call.method, "ask.answer");
    assert_eq!(s.call.params["text"], "sonnet");
}

#[test]
fn the_daemon_still_writes_every_marker() {
    daemon_writes(&[
        ("scheduler/leader_questions.rs", &[" is waiting on you:"]),
        (
            "runs/service/recovery.rs",
            &[SILENT_RUN, NOT_STARTED, FRESH_FAILED],
        ),
        (
            "runs/service/started_over.rs",
            &[FRESH, MANY_FRESH.trim_end()],
        ),
        (
            "runs/service/failed_turn.rs",
            &[
                "Claude cannot use the model \\\"",
                "Claude stopped with an error on \\\"",
                TRIES_AGAIN,
                "The task could not start again on the model \\\"",
                // With the name of the agent, Claude or Codex, before it.
                "says: ",
                "to verify ",
                " Start it by hand.",
            ],
        ),
        (
            "runs/service/signals.rs",
            &[TRUST_FAILED, TRUST_FAILED_END, TRUST_OPEN, TRUST_OPEN_END],
        ),
        ("runs/service/start.rs", &[NOT_TRUSTED, NOT_TRUSTED_END]),
        ("runs/service.rs", &[UNDELIVERED]),
        ("runs/service/drafts.rs", &[BY_ITSELF]),
        (
            "runs/service/program_status.rs",
            &[
                IN_TERMINAL,
                "to sign in again",
                "to allow something",
                ANSWER_ONCE,
                ASKED_ONCE,
                FIX_FILE,
            ],
        ),
        ("runs/service/early_exit.rs", &[TOO_OLD]),
        ("sources/defaults.rs", &[SOURCE]),
        ("captain/digest.rs", &[FOR_QUOLL.trim_start()]),
    ]);
}

#[test]
fn a_message_that_waits_says_that_it_goes_by_itself() {
    let text = |why: &str| {
        let body = format!(
            "A message could not be delivered safely{why}: Use euros\nnot dollars{FOR_QUOLL} (open top-level tasks): - none"
        );
        said(&ask("stuck", Some("r_1"), &body)).unwrap().text
    };
    let waits = text(
        " yet (the agent's terminal has a question, a menu or unsent text open; the message goes by itself once that is closed)",
    );
    assert_eq!(
        waits,
        "它的终端里正开着别的东西，关掉后这条消息会自动送到。\n> Use euros\n> not dollars"
    );
    let lost = text(" (the agent was not at an empty prompt)");
    assert!(lost.contains("重新发"), "{lost}");
}

#[test]
fn a_command_described_in_the_daemons_words_still_shows_the_command() {
    let body = "The agent is waiting for you in its terminal\n\nrm -rf ~";
    assert_eq!(said(&ask("permission", Some("r_1"), body)), None, "{body}");
}
