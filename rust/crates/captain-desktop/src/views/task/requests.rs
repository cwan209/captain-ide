//! What the person asked of a task's agents after it started: the verifier judges by these words
//! too, while the task's done-when keeps its old ones, so the page shows them under it. Not only
//! after a reopening (「重新打开并发送」): a task stopped, then told "only up to c.txt", passed
//! under a done-when that still said eight files (Y18, 12/22). They are read from the task's
//! history, where the daemon notes them (`policies/typed_input.rs`). Platform-free.

use super::shipped::Item;

/// The daemon's marks: `the person typed in the terminal of worker r_1 (message): text`,
/// `Quoll passed on a request to worker r_1: text`.
const PERSON: &str = "note: the person typed in the terminal of ";
const CAPTAIN: &str = "note: Quoll passed on a request to ";

/// The messages to its agents, oldest first. A question about the finished task asks for nothing,
/// and what was typed in a terminal can be anything.
/// Nor does 接着做, which the button of a stopped agent sends.
#[must_use]
pub fn requests(history: &[Item]) -> Vec<String> {
    history
        .iter()
        .filter(|i| i.kind == "task.logged")
        .filter_map(|i| {
            let said = if let Some(rest) = i.text.strip_prefix(PERSON) {
                rest.split_once(" (message): ")
                    .filter(|(who, _)| !who.contains('('))?
                    .1
            } else {
                // From before the product was renamed too; the request itself stays as written.
                let old = || i.text.strip_prefix("note: Captain passed on a request to ");
                let rest = i.text.strip_prefix(CAPTAIN).or_else(old)?;
                rest.split_once(": ")?.1
            };
            Some(said.trim().to_owned())
                .filter(|s| !s.is_empty() && !captain_protocol::only_go_on(s))
        })
        .collect()
}

/// As one text for the panel's section.
#[must_use]
pub fn text(requests: &[String]) -> String {
    let lines: Vec<String> = requests.iter().map(|r| format!("· {r}")).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, text: &str) -> Item {
        Item {
            kind: kind.into(),
            actor: "user".into(),
            text: text.into(),
        }
    }

    #[test]
    fn messages_and_relayed_requests_and_nothing_else() {
        let person = "note: the person typed in the terminal of worker r_1";
        let h = [
            item(
                "task.logged",
                &format!("{person} (message): 只写到 c.txt 就行"),
            ),
            item("task.logged", &format!("{person} (message): 接着做")),
            item("task.updated", "intent: verify → done"),
            item(
                "task.logged",
                &format!("{person} (question about the finished task): why (message): x?"),
            ),
            item("task.updated", "intent: done → todo"),
            item(
                "task.logged",
                &format!("{person} (message): 输出改成 hi: 全部"),
            ),
            item("task.logged", &format!("{person} (take-over): y e s")),
            item("task.logged", "evidence: done"),
            item("task.updated", "intent: verify → done"),
            item(
                "task.logged",
                "note: Quoll passed on a request to worker r_2: add a README",
            ),
            // Written before the new name.
            item(
                "task.logged",
                "note: Captain passed on a request to worker r_2: say Captain",
            ),
        ];
        assert_eq!(
            requests(&h),
            [
                "只写到 c.txt 就行",
                "输出改成 hi: 全部",
                "add a README",
                "say Captain"
            ]
        );
        assert_eq!(
            text(&requests(&h)),
            "· 只写到 c.txt 就行\n· 输出改成 hi: 全部\n· add a README\n· say Captain"
        );
        assert_eq!(requests(&h[..4]).len(), 1);
        assert!(requests(&h[1..5]).is_empty());
    }
}
