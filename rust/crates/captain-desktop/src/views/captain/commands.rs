//! A command written for the person to run gets the ▶ block even when it was not fenced as shell
//! (Luke 12/22: "no runnable command"): alone on its line in backticks, or in a fence without a
//! language. What stands inside a sentence stays inline code.

/// First words that are commands, not prose or names.
const PROGRAMS: &[&str] = &[
    "aws",
    "brew",
    "bun",
    "capi",
    "cargo",
    "cat",
    "cd",
    "chmod",
    "cp",
    "curl",
    "docker",
    "gh",
    "git",
    "go",
    "gradle",
    "grep",
    "helm",
    "kubectl",
    "ls",
    "make",
    "mkdir",
    "mv",
    "mvn",
    "node",
    "npm",
    "npx",
    "open",
    "pip",
    "pip3",
    "pnpm",
    "psql",
    "python",
    "python3",
    "rm",
    "ssh",
    "sudo",
    "tail",
    "terraform",
    "uv",
    "yarn",
];

/// The command of a line that is only that, in backticks.
#[must_use]
pub fn alone(line: &str) -> Option<&str> {
    let line = line.trim_end();
    let inner = line.strip_prefix('`')?.strip_suffix('`')?.trim();
    let cmd = inner.strip_prefix("$ ").unwrap_or(inner);
    (!cmd.contains('`') && runs(cmd)).then_some(cmd)
}

/// The language of a fence that names none, from its first line.
#[must_use]
pub fn language(first: &str) -> Option<&'static str> {
    let first = first.trim();
    match first.strip_prefix("$ ") {
        Some(cmd) => runs(cmd).then_some("console"),
        None => runs(first).then_some("bash"),
    }
}

fn runs(cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let script = first.starts_with("./") && first.len() > 2;
    // One word is the program's name; `<id>` is for the person to fill in, a redirect to a shell.
    (script || PROGRAMS.contains(&first) && words.next().is_some())
        && !(cmd.contains('<') && cmd.contains('>'))
}

#[cfg(test)]
mod tests {
    use super::super::refs::Known;
    use super::super::rich;

    fn show(text: &str) -> String {
        rich::sanitize(text, &Known::default())
    }

    #[test]
    fn a_command_alone_becomes_a_shell_block() {
        assert_eq!(
            show("Start it:\n`npm run dev`\nThen look."),
            "Start it:  \n```bash\nnpm run dev\n```\nThen look."
        );
        assert_eq!(show("`$ ./run.sh`"), "```bash\n./run.sh\n```\n");
        assert_eq!(show("```\ngit log\n```"), "```bash\ngit log\n```");
        assert_eq!(
            show("```\n$ git log\nabc\n```"),
            "```console\n$ git log\nabc\n```"
        );
    }

    #[test]
    fn names_mentions_and_output_stay_as_written() {
        for text in [
            "Run `npm run dev` first",
            "`git`",
            "`feature/login page`",
            "`capi task show <id>`",
            "- `npm test`",
            "```\nerror: no such file\n```",
            "```text\ngit log\n```",
        ] {
            assert_eq!(show(text), text);
        }
    }
}
