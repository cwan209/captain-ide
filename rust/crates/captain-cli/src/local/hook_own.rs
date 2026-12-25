//! Which commands are nothing but a word to Quoll. On macOS the sandbox of `agy` (1.6.4) keeps
//! every command from the daemon's socket, so an agent runs `capi` outside it. The daemon checks
//! what the agent may do; a card for each would ask the person about nothing.

/// What an agent's `capi` is for: commands that only send a request to the daemon. The others work
/// on this computer by themselves (`daemon`, `upgrade`, `uninstall`…).
const ASKS_THE_DAEMON: [&str; 10] = [
    "artifact", "ask", "browser", "comment", "lesson", "task", "verdict", "wait", "whoami", "wiki",
];

/// The words of `line`, if a shell makes nothing of it but one program with these arguments.
fn plain_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            // Single quotes keep everything; in double ones these still do something.
            (Some('"'), '$' | '`' | '!') => return None,
            // A backslash there only takes away what the next character means.
            (Some('"'), '\\') => match chars.next() {
                Some(plain @ ('"' | '\\' | '$' | '`')) => {
                    word.get_or_insert_default().push(plain);
                }
                _ => return None,
            },
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ' ' | '\t') => words.extend(word.take()),
            (None, _) if c.is_alphanumeric() || "-_./:=,@+%".contains(c) => {
                word.get_or_insert_default().push(c);
            }
            // Everything else outside quotes may mean something to a shell.
            (None, _) => return None,
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// Whether `command` is one plain `capi …` that asks the daemon for something.
pub(super) fn only_tells_quoll(command: &str) -> bool {
    let Some(words) = plain_words(command) else {
        return false;
    };
    let [program, group, rest @ ..] = &words[..] else {
        return false;
    };
    // `capi` itself reads these files, and out here nothing keeps it from the person's secrets.
    let reads_a_file = |w: &String| w.starts_with("--") && w.contains("file");
    program == "capi"
        && ASKS_THE_DAEMON.contains(&group.as_str())
        && !(group == "task" && rest.iter().any(|w| w == "open"))
        && !rest.iter().any(reads_a_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_word_to_quoll_needs_no_card() {
        for yes in [
            "capi whoami --json",
            "capi task set t_1 --intent verify --expect-version 3",
            "capi ask create --task-id t_1 --body \"Which one; a & b?\"",
            "capi comment add t_1 --body 'costs $5\nand `more`'",
            r#"capi ask create "\"abc\" or \"x; ls\"?" --options "\$5""#,
            "capi wait --any a_1:answered,dismissed --timeout 90s",
        ] {
            assert!(only_tells_quoll(yes), "{yes}");
        }
    }

    #[test]
    fn what_does_more_than_that_is_no_such_word() {
        for no in [
            "",
            "capi",
            "capi whoami; rm -rf x",
            "capi whoami && ls",
            "capi whoami\nls",
            "capi whoami | sh",
            "capi whoami > /etc/hosts",
            "capi ask create --body \"$(cat key)\"",
            "capi ask create --body \"`cat key`\"",
            r#"capi ask create "a\"; ls"#,
            r#"capi ask create "a\\"; ls"#,
            r#"capi ask create "a\\$(cat key)""#,
            r#"capi ask create "a\!b""#,
            "capi ask create --body 'open",
            "capi ask create --body-file /home/me/.captain/user.key",
            "capi task open t_1",
            "capi --json task open t_1",
            "capi daemon run",
            "capi upgrade",
            "capi hook Stop",
            "/tmp/capi whoami",
            "./capi whoami",
            "X=1 capi whoami",
            "CAPTAIN_TOKEN=x capi whoami",
        ] {
            assert!(!only_tells_quoll(no), "{no}");
        }
    }
}
