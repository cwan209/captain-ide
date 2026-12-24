//! Captain crashed while it answered and could not go on: the messages it may not have answered, which
//! only the person can send again.

use super::{Next, Said, some};
use crate::{t, tf};

const STOPPED: &str = "Quoll stopped unexpectedly and could not go on.";
const LIST: &str = " It may not have answered or handled:\n\n";
const PERSON: &str = "The person: ";

/// The numbered messages. A message can hold blank lines and numbers of its own, so only the next
/// number in the row starts a new one.
fn messages(b: &str) -> Vec<&str> {
    let Some((_, mut rest)) = b.split_once(LIST) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    rest = rest.strip_prefix("1. ").unwrap_or(rest);
    for n in 2.. {
        match rest.split_once(&format!("\n\n{n}. ")) {
            Some((one, more)) => {
                out.push(one.trim());
                rest = more;
            }
            None => break,
        }
    }
    out.push(rest.trim());
    out
}

/// The person's own messages, to copy and send again.
#[must_use]
pub fn to_send_again(b: &str) -> Option<String> {
    let mine: Vec<&str> = messages(b)
        .into_iter()
        .filter_map(|m| m.strip_prefix(PERSON))
        .collect();
    (!mine.is_empty()).then(|| mine.join("\n\n"))
}

pub(super) fn unanswered(b: &str) -> Option<Said> {
    // `b` as written: the person's own messages are in it.
    if !captain_protocol::renamed(b).starts_with(STOPPED) {
        return None;
    }
    let label = t!("Quoll 停了", "Quoll stopped");
    let all = messages(b);
    let mine: Vec<String> = all
        .iter()
        .filter_map(|m| m.strip_prefix(PERSON))
        .map(|m| {
            let quoted: Vec<String> = m.lines().map(|l| format!("> {l}")).collect();
            quoted.join("\n")
        })
        .collect();
    if mine.is_empty() {
        return some(
            label,
            t!(
                "Quoll 意外停了，没能重新启动。给它发条消息，它就会重新开始。",
                "Quoll stopped unexpectedly and could not start again. Send it a message to start it."
            )
            .to_owned(),
            Next::SendAgain,
        );
    }
    let n = mine.len();
    let mine = mine.join("\n\n");
    some(
        label,
        tf!(
            "Quoll 意外停了，没能重新启动。你的这 {n} 条消息它可能没有回答。它们不会自动补发，请重新发一遍，Quoll 会随之启动：\n\n{mine}",
            "Quoll stopped unexpectedly and could not start again. It may not have answered these messages of yours ({n}) and they are not sent again by themselves. Send them once more; that also starts Quoll:\n\n{mine}"
        ),
        Next::SendAgain,
    )
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{ask, daemon_writes, reads_well};
    use super::*;

    const HEAD: &str = "Quoll stopped unexpectedly and could not go on. Write to it to start it again. It may not have answered or handled:\n\n";

    #[test]
    fn it_says_to_send_the_messages_again() {
        let two = format!(
            "{HEAD}1. The person: 导出 CSV\n\n1. 带表头\n\n2. Task \"X\" is done.\n\n3. The person: 还有 PDF"
        );
        assert_eq!(
            to_send_again(&two).as_deref(),
            Some("导出 CSV\n\n1. 带表头\n\n还有 PDF")
        );
        let event = format!("{HEAD}1. Task \"X\" is done.");
        assert_eq!(to_send_again(&event), None);
        reads_well(vec![(ask("stuck", None, &event), "", Next::SendAgain)]);
        let s = unanswered(&two).unwrap();
        assert!(
            s.text.contains("这 2 条消息")
                && s.text.contains("> 导出 CSV\n> \n> 1. 带表头\n\n> 还有 PDF")
                && !s.text.contains("Task"),
            "{}",
            s.text
        );
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[
            (
                "captain/service/crashed.rs",
                &[STOPPED, " It may not have answered or handled:\\n\\n"],
            ),
            ("captain/service/unanswered.rs", &[PERSON]),
        ]);
    }
}
