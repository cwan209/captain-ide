//! What people and agents type for something that has another name here. Spelling cannot find
//! these: `task done` is close to `task move`, and is neither.

const FINISHED: &str = "task set <id> --intent <verify|done> --expect-version <version>";
const QUESTION: &str = "ask create \"<question>\"";

/// `*` stands for no noun: `capi restart`.
const MEANT: &[(&str, &[&str], &str)] = &[
    ("task", &["done", "finish", "complete", "close"], FINISHED),
    (
        "task",
        &["cancel", "abort"],
        "task set <id> --intent cancelled --expect-version <version>",
    ),
    ("task", &["start", "run", "assign"], "run start <task>"),
    ("task", &["status", "info"], "task get <id>"),
    (
        "task",
        &["approve", "accept"],
        "plan approve <id> --expect-version <version>",
    ),
    (
        "task",
        &["rename", "title"],
        "task set <id> --title \"…\" --expect-version <version>",
    ),
    (
        "task",
        &["comment", "comments"],
        "comment list --task-id <task>",
    ),
    (
        "task",
        &["note", "evidence"],
        "task log <id> --kind evidence --text \"…\"",
    ),
    ("task", &["children", "subtasks"], "task tree <id>"),
    ("task", &["search", "find"], "task tree"),
    (
        "task",
        &["depends", "dependencies"],
        "task block <blocker> <blocked>",
    ),
    ("run", &["kill", "cancel", "end"], "run stop <id> --yes"),
    ("run", &["status", "info"], "run get <id>"),
    ("run", &["output", "tail", "logs"], "run log <id>"),
    (
        "run",
        &["message", "tell", "write"],
        "run send <id> --text \"…\"",
    ),
    ("ask", &["new", "question", "user"], QUESTION),
    ("ask", &["reply", "respond"], "ask answer <id> --text \"…\""),
    ("ask", &["get", "show"], "ask list"),
    ("ask", &["close", "cancel", "delete"], "ask dismiss <id>"),
    (
        "plan",
        &["create", "edit", "add", "update"],
        "plan prose <task> --prose-file <file> --expect-version <version>",
    ),
    ("plan", &["comments"], "comment list --root-id <task>"),
    ("comment", &["show", "get"], "comment list"),
    ("wiki", &["new"], "wiki create"),
    ("wiki", &["get"], "wiki show <page>"),
    ("wiki", &["update"], "wiki edit <page>"),
    (
        "verdict",
        &["pass", "partial", "fail"],
        "verdict record --result <pass|partial|fail>",
    ),
    ("repo", &["list", "ls", "show"], "repos"),
    ("artifact", &["show", "get"], "artifact list"),
    ("artifact", &["new"], "artifact add"),
    ("connector", &["show", "test", "status"], "connector list"),
    ("pr", &["create", "new", "open"], "task pr <task>"),
    ("pr", &["list", "ls", "show"], "task prs <task>"),
    (
        "evidence",
        &["add"],
        "task log <id> --kind evidence --text \"…\"",
    ),
    ("*", &["done", "finish", "complete"], FINISHED),
    ("*", &["start"], "daemon start"),
    ("*", &["stop"], "daemon stop"),
    ("*", &["restart"], "daemon restart"),
    ("*", &["logs"], "daemon logs"),
    ("*", &["login", "connect"], "connector login <name>"),
];

/// The command `words` was meant to be, ready to stand between backticks.
#[must_use]
pub fn meant(words: &[String]) -> Option<&'static str> {
    let first = words.first()?.as_str();
    let (noun, verb) = match words.get(1) {
        Some(v) if MEANT.iter().any(|(n, _, _)| *n == first) => (first, v.as_str()),
        _ => ("*", first),
    };
    // `capi ask "which colour?"`
    if noun == "ask" && verb.contains(' ') {
        return Some(QUESTION);
    }
    MEANT
        .iter()
        .find(|(n, verbs, _)| *n == noun && verbs.contains(&verb))
        .map(|(_, _, c)| *c)
}

#[cfg(test)]
mod tests {
    use captain_protocol::Api;

    use super::*;
    use crate::commands::CommandTable;

    fn w(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn every_command_named_here_exists() {
        let t = CommandTable::build(Api::get().unwrap()).unwrap();
        for (noun, verbs, command) in MEANT {
            assert!(
                command.starts_with("daemon ") || t.matches(&w(command)).is_some(),
                "{command}"
            );
            for v in *verbs {
                let typed = if *noun == "*" {
                    w(v)
                } else {
                    w(&format!("{noun} {v}"))
                };
                assert!(t.matches(&typed).is_none(), "{typed:?} is a command");
            }
        }
    }

    #[test]
    fn other_words_for_a_command() {
        assert_eq!(meant(&w("repo list")), Some("repos"));
        assert_eq!(meant(&w("restart")), Some("daemon restart"));
        assert_eq!(meant(&w("done")), Some(FINISHED));
        assert_eq!(
            meant(&["ask".into(), "which colour?".into()]),
            Some(QUESTION)
        );
        assert_eq!(meant(&w("task frob")), None);
        assert_eq!(meant(&w("run")), None);
    }
}
