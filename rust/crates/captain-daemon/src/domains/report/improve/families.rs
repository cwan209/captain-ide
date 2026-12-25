//! Which commands are of one kind. Two agents never write the same line for the same step, so
//! commands are told apart by the program they run, not by their text.

/// Programs that only look, move about or glue others together.
const GLUE: [&str; 48] = [
    "[", "[[", "awk", "break", "cat", "cd", "chmod", "cp", "cut", "date", "diff", "done", "echo",
    "exit", "export", "false", "fi", "find", "for", "grep", "head", "kill", "local", "ls", "mkdir",
    "mktemp", "mv", "nl", "printf", "ps", "pwd", "return", "rg", "rm", "sed", "set", "sleep",
    "sort", "tail", "tee", "test", "touch", "tr", "true", "uniq", "wc", "which", "xargs",
];
/// Words before a program.
const BEFORE: [&str; 12] = [
    "!", "do", "else", "env", "exec", "if", "nohup", "then", "time", "timeout", "until", "while",
];
/// Programs whose first word says what they do.
const WITH_WORD: [&str; 14] = [
    "bun", "cargo", "capi", "docker", "gh", "git", "go", "just", "kubectl", "make", "npm", "npx",
    "pnpm", "yarn",
];

/// Programs that run a file: that file is what is run. Without one they run what the agent just
/// wrote, which is different work each time.
const INTERPRETERS: [&str; 11] = [
    "bash", "deno", "node", "perl", "php", "python", "python3", "ruby", "sh", "tsx", "zsh",
];

/// The command without the bodies of its here-documents: a script an agent writes is not run.
fn without_documents(command: &str) -> String {
    let mut out = String::new();
    let mut until: Option<String> = None;
    for line in command.lines() {
        if let Some(end) = &until {
            if line.trim() == end {
                until = None;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if let Some((_, rest)) = line.split_once("<<")
            && !rest.starts_with('<')
        {
            let word: String = rest
                .trim_start_matches('-')
                .trim_start()
                .trim_start_matches(['\'', '"', '\\'])
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            until = (!word.is_empty()).then_some(word);
        }
    }
    out
}

/// The single commands of a script. What is in quotes is text, whatever it looks like: a verifier
/// that only wrote about a command did not run it.
fn simple_commands(script: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = None;
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\n' | ';' | '|' | '&') => {
                out.push(String::new());
                continue;
            }
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            (None | Some('"'), '\\') => {
                chars.next();
                continue;
            }
            _ => {}
        }
        // A word in quotes stays one word.
        let c = if quote.is_some() && c.is_whitespace() {
            '_'
        } else {
            c
        };
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out
}

/// Commands that only look at a repository.
const LOOKS: [&str; 9] = [
    "git blame",
    "git branch",
    "git diff",
    "git grep",
    "git log",
    "git ls-files",
    "git rev-parse",
    "git show",
    "git status",
];

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn kind_of(simple: &str) -> Option<String> {
    let mut words = simple
        .split_whitespace()
        .map(|w| w.trim_matches(|c| "(){}\"'`$".contains(c)))
        .filter(|w| !w.is_empty())
        .skip_while(|w| is_assignment(w) || BEFORE.contains(w))
        .skip_while(|w| w.chars().all(|c| c.is_ascii_digit()));
    let program = words.next()?.rsplit('/').next()?;
    let named = program
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !named || program.is_empty() || GLUE.contains(&program) || program.starts_with('-') {
        return None;
    }
    if INTERPRETERS.contains(&program) {
        let file = words.find(|w| !w.starts_with('-'))?;
        let name = file.rsplit('/').next().unwrap_or(file);
        return name.contains('.').then(|| format!("{program} {name}"));
    }
    if !WITH_WORD.contains(&program) {
        return Some(program.to_owned());
    }
    let mut words = words.filter(|w| !w.starts_with('-'));
    let first = words.next().unwrap_or_default();
    let more = if first == "run" { words.next() } else { None };
    Some(
        [program, first, more.unwrap_or_default()]
            .join(" ")
            .trim_end()
            .to_owned(),
    )
}

/// The kind of a shell command, from the first program in it that does something; one that works
/// a web page is told by that. `None`: it only looks at files.
#[must_use]
pub fn family(command: &str) -> Option<String> {
    let script = without_documents(command);
    let kinds: Vec<String> = simple_commands(&script)
        .iter()
        .filter_map(|c| kind_of(c))
        .filter(|k| !LOOKS.contains(&k.as_str()))
        .collect();
    kinds
        .iter()
        .find(|k| *k == "capi browser")
        .or_else(|| kinds.first())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::family;

    #[test]
    fn a_command_is_known_by_the_program_that_does_the_work() {
        for (command, kind) in [
            ("cd /w/tree && npm run seed", Some("npm run seed")),
            (
                "DB=/tmp/x PORT=4171 npm start > /tmp/log 2>&1 &",
                Some("npm start"),
            ),
            (
                "T=$(mktemp)\nfor i in 1 2; do curl -s localhost:4171; done",
                Some("curl"),
            ),
            (
                "R=$(capi browser snapshot --tab t1 | grep Login); capi browser click $R",
                Some("capi browser"),
            ),
            ("npm run seed; capi browser open x", Some("capi browser")),
            (
                "cat > a.js <<'EOF'\nimport x\nnode b.js\nEOF\nnode a.js",
                Some("node a.js"),
            ),
            ("timeout 60 ./node_modules/.bin/vitest run", Some("vitest")),
            (
                "git --no-pager log -3; git commit -qm x",
                Some("git commit"),
            ),
            (
                "capi verdict record --summary 'All right.\ncapi browser shows it.'",
                Some("capi verdict"),
            ),
            ("echo it\\'s; make check", Some("make check")),
            ("python3 - <<'E'\nopen('a.ts')\nE", None),
            ("sed -n 1,40p src/a.ts; grep -rn foo src", None),
            ("", None),
        ] {
            assert_eq!(family(command).as_deref(), kind, "{command}");
        }
    }
}
