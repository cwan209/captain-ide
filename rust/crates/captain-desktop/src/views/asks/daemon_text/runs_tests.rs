use super::super::said;
use super::super::testkit::{ask, daemon_writes, reads_well};
use super::*;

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
                "Source github-pr keeps failing to poll: gh: not signed in\nCaptain retries with backoff (at most hourly). After fixing it (for github-pr usually `gh auth status`), `capi source poll github-pr` checks now; `capi source set github-pr --no-enabled` silences it.",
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
                "Run r_01a2 could not resume its session, and a fresh start failed too. Start it again.",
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
fn the_daemon_still_writes_every_marker() {
    daemon_writes(&[
        ("scheduler/leader_questions.rs", &[" is waiting on you:"]),
        (
            "runs/service/recovery.rs",
            &[SILENT_RUN, NOT_STARTED, FRESH, FRESH_FAILED],
        ),
        ("runs/service/signals.rs", &[TRUST_FAILED, TRUST_FAILED_END]),
        ("runs/service.rs", &[UNDELIVERED]),
        (
            "runs/service/program_status.rs",
            &[IN_TERMINAL, "to sign in again", "to allow something"],
        ),
        ("sources/defaults.rs", &[SOURCE]),
    ]);
}

#[test]
fn a_command_described_in_the_daemons_words_still_shows_the_command() {
    let body = "The agent is waiting for you in its terminal\n\nrm -rf ~";
    assert_eq!(said(&ask("permission", Some("r_1"), body)), None, "{body}");
}
