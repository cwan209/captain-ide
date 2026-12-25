//! Words that only set an agent going again. The app's 接着做 / Go on button sends them for a
//! stopped agent, and people type them: they ask nothing of the work, so neither the verifier nor
//! the task's page counts them among what the person asked for later.

const GO_ON: [&str; 13] = [
    "go on",
    "continue",
    "keep going",
    "carry on",
    "resume",
    "please continue",
    "接着做",
    "接着",
    "继续",
    "继续做",
    "继续吧",
    "接着做吧",
    "请继续",
];

/// Whether `text` says no more than that the agent shall go on.
#[must_use]
pub fn only_go_on(text: &str) -> bool {
    let said = text
        .trim_matches(|c: char| c.is_whitespace() || ".!,。！，".contains(c))
        .to_lowercase();
    GO_ON.contains(&said.as_str())
}

#[cfg(test)]
mod tests {
    use super::only_go_on;

    #[test]
    fn nothing_but_going_on() {
        for t in ["Go on", "接着做", " 继续。\n", "Continue!"] {
            assert!(only_go_on(t), "{t}");
        }
        for t in [
            "",
            "继续，再加个 --json",
            "go on with the second option",
            "接着做第三步",
            "好",
        ] {
            assert!(!only_go_on(t), "{t}");
        }
    }
}
