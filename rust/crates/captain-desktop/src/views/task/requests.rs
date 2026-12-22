//! What a finished task was reopened for (「重新打开并发送」): the verifier counts each request as one
//! more criterion, while the task's done-when keeps its old words, so the page shows them too.
//! They are read from the task's history, where the daemon notes them
//! (`policies/typed_input.rs`). Platform-free.

use super::shipped::Item;

/// The daemon's marks: `the person typed in the terminal of worker r_1 (message): text`,
/// `Captain passed on a request to worker r_1: text`.
const PERSON: &str = "note: the person typed in the terminal of ";
const CAPTAIN: &str = "note: Captain passed on a request to ";

/// The requests since the task was first reopened, oldest first. What was said before belongs to
/// the first round, and a question about the finished task asks for nothing.
#[must_use]
pub fn requests(history: &[Item]) -> Vec<String> {
    history
        .iter()
        .skip_while(|i| !reopened(i))
        .filter(|i| i.kind == "task.logged")
        .filter_map(|i| {
            let said = if let Some(rest) = i.text.strip_prefix(PERSON) {
                rest.split_once(" (message): ")
                    .filter(|(who, _)| !who.contains('('))?
                    .1
            } else {
                i.text.strip_prefix(CAPTAIN)?.split_once(": ")?.1
            };
            Some(said.trim().to_owned()).filter(|s| !s.is_empty())
        })
        .collect()
}

fn reopened(i: &Item) -> bool {
    i.kind == "task.updated"
        && ["done", "cancelled"]
            .iter()
            .any(|was| i.text.contains(&format!("intent: {was} → todo")))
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
    fn only_requests_after_the_first_reopening() {
        let person = "note: the person typed in the terminal of worker r_1";
        let h = [
            item("task.logged", &format!("{person} (message): early words")),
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
                "note: Captain passed on a request to worker r_2: add a README",
            ),
        ];
        assert_eq!(requests(&h), ["输出改成 hi: 全部", "add a README"]);
        assert_eq!(text(&requests(&h)), "· 输出改成 hi: 全部\n· add a README");
        assert!(requests(&h[..3]).is_empty());
    }
}
